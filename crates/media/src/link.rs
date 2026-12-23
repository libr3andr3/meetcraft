// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keeps a session's media going: starts it on entering a meeting, carries the offer and the
//! answer, follows the mute, camera and share buttons and the devices chosen, says whose
//! picture goes on which line, and stops on leaving.

use crate::VIDEO_SLOTS;
use crate::client::{AudioIn, AudioOut, MediaClient, MediaUp};
use crate::video::{RgbaFrame, VideoKey};
use crate::vsend::VideoIn;
use meetcraft_engine::{HostRequest, NoticeKind, Session};
use meetcraft_model::ParticipantId;
use meetcraft_proto::{ClientMsg, WatchLine};
use serde_json::json;

/// The devices of this computer, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceList {
    pub microphones: Vec<String>,
    pub speakers: Vec<String>,
    pub cameras: Vec<String>,
    /// Windows that can be shared: `(id, title)`.
    pub windows: Vec<(u32, String)>,
}

impl DeviceList {
    /// Look at what is connected now.
    pub fn look() -> DeviceList {
        #[cfg(feature = "devices")]
        {
            let (microphones, speakers) = crate::devices::list();
            DeviceList { microphones, speakers, cameras: crate::camera::list(), windows: crate::screen::windows() }
        }
        #[cfg(not(feature = "devices"))]
        DeviceList::default()
    }
}

/// A picture and whose it is.
pub struct ShownFrame {
    pub who: ParticipantId,
    pub screen: bool,
    pub frame: RgbaFrame,
}

pub struct MediaLink {
    /// `None`: this computer's devices, as the session's settings name them.
    audio_override: Option<(AudioIn, AudioOut)>,
    /// Instead of a camera (tests, bots).
    pub camera_override: Option<VideoIn>,
    client: Option<MediaClient>,
    /// True once this meeting's media failed: it isn't tried over and over.
    failed: bool,
    pub connected: bool,
    devices: (String, String),
    camera: Option<VideoIn>,
    share: Option<VideoIn>,
    watch: Vec<Option<WatchLine>>,
    watch_sent: bool,
    waker: Option<crate::video::Waker>,
    #[cfg(feature = "devices")]
    injector: Option<crate::screen::Injector>,
}

impl MediaLink {
    /// Sound from and to the given places (tests, bots).
    pub fn new(input: AudioIn, output: AudioOut) -> Self {
        MediaLink::make(Some((input, output)))
    }

    /// Sound from the microphone and to the speakers the session's settings name.
    pub fn with_devices() -> Self {
        MediaLink::make(None)
    }

    fn make(audio_override: Option<(AudioIn, AudioOut)>) -> Self {
        MediaLink {
            audio_override,
            camera_override: None,
            client: None,
            failed: false,
            connected: false,
            devices: (String::new(), String::new()),
            camera: None,
            share: None,
            watch: Vec::new(),
            watch_sent: false,
            waker: None,
            #[cfg(feature = "devices")]
            injector: None,
        }
    }

    /// Have `wake` called whenever a new picture is ready to show (a window repaints then,
    /// instead of at its next tick).
    pub fn on_picture(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.waker = Some(std::sync::Arc::new(wake));
        if let Some(c) = &self.client {
            c.frames.set_waker(self.waker.clone());
        }
    }

    /// How loud the microphone is (dB below full scale), when media is running.
    pub fn mic_level(&self) -> Option<u8> {
        self.client.as_ref().map(MediaClient::mic_level)
    }

    /// The pictures there are to show now, with whose they are.
    pub fn frames(&self, session: &Session) -> Vec<ShownFrame> {
        let (Some(client), Some(me)) = (&self.client, session.me) else { return Vec::new() };
        let mut out = Vec::new();
        for screen in [false, true] {
            if let Some(frame) = client.frames.get(VideoKey::Mine { screen }) {
                out.push(ShownFrame { who: me, screen, frame });
            }
        }
        for (i, line) in self.watch.iter().enumerate() {
            if let Some(l) = line
                && let Some(frame) = client.frames.get(VideoKey::Line(i))
            {
                out.push(ShownFrame { who: l.who, screen: l.screen, frame });
            }
        }
        out
    }

    fn stop(&mut self) {
        self.client = None;
        self.connected = false;
        self.camera = None;
        self.share = None;
        self.watch.clear();
        self.watch_sent = false;
        #[cfg(feature = "devices")]
        {
            self.injector = None;
        }
    }

    pub fn pump(&mut self, session: &mut Session) {
        if !session.in_meeting() {
            self.stop();
            self.failed = false;
            return;
        }
        let wanted_devices = (session.settings.microphone.clone(), session.settings.speaker.clone());
        let audio = |d: &(String, String)| (AudioIn::Device(d.0.clone()), AudioOut::Device(d.1.clone()));
        if self.client.is_none() && !self.failed {
            let Some(server) = session.link.as_ref().map(|l| l.server.clone()) else { return };
            let (input, output) = self.audio_override.clone().unwrap_or_else(|| audio(&wanted_devices));
            let client = MediaClient::start(&server, input, output);
            client.frames.set_waker(self.waker.clone());
            self.client = Some(client);
            self.devices = wanted_devices.clone();
        }
        let Some(client) = &self.client else { return };

        // Another microphone or other speakers were chosen.
        if self.audio_override.is_none() && self.devices != wanted_devices {
            let (input, output) = audio(&wanted_devices);
            client.audio_devices(input, output);
            self.devices = wanted_devices;
        }

        let mut failed = None;
        let mut stop_video: Vec<(bool, String)> = Vec::new();
        while let Some(up) = client.poll() {
            match up {
                MediaUp::Offer(sdp) => session.requests.push(HostRequest::Send(ClientMsg::Offer { sdp })),
                MediaUp::Connected => {
                    self.connected = true;
                    self.watch_sent = false;
                    session.notice(NoticeKind::Info, "Audio and video are connected.");
                }
                MediaUp::Failed(why) => failed = Some(why),
                MediaUp::VideoFailed { screen, why } => stop_video.push((screen, why)),
            }
        }
        if let Some(sdp) = session.media_answer.take() {
            client.answer(sdp);
        }
        let mine = session.my().cloned();
        client.set_muted(mine.as_ref().is_none_or(|p| p.muted));

        // The camera and the shared screen follow their buttons (and the camera chosen).
        let want_camera = mine
            .as_ref()
            .is_some_and(|p| p.video)
            .then(|| self.camera_override.clone().unwrap_or_else(|| VideoIn::Camera(session.settings.camera.clone())));
        if want_camera != self.camera {
            client.video(false, want_camera.clone());
            self.camera = want_camera;
        }
        let want_share = mine.as_ref().is_some_and(|p| p.sharing).then(|| VideoIn::Screen(session.share_target.clone()));
        if want_share != self.share {
            client.video(true, want_share.clone());
            self.share = want_share;
            #[cfg(feature = "devices")]
            {
                self.injector = None;
            }
        }
        for (screen, why) in stop_video {
            session.notice(NoticeKind::Warning, why);
            let _ = session.run(if screen { "share.stop" } else { "video.stop" }, &json!({}));
            if screen { self.share = None } else { self.camera = None }
        }

        // Whose picture goes on which line: shared screens first, then cameras, as many as fit.
        let me = session.me;
        let mut lines: Vec<Option<WatchLine>> = Vec::new();
        if let Some(m) = &session.meeting {
            let others = || m.participants.iter().filter(|p| Some(p.id) != me);
            lines.extend(others().filter(|p| p.sharing).map(|p| Some(WatchLine { who: p.id, screen: true })));
            lines.extend(others().filter(|p| p.video).map(|p| Some(WatchLine { who: p.id, screen: false })));
        }
        lines.truncate(VIDEO_SLOTS);
        // Someone already on a line stays on it, so that their picture doesn't jump.
        let mut placed: Vec<Option<WatchLine>> = vec![None; VIDEO_SLOTS];
        let mut rest = Vec::new();
        for l in lines.into_iter().flatten() {
            match self.watch.iter().position(|w| *w == Some(l)) {
                Some(i) if i < VIDEO_SLOTS => placed[i] = Some(l),
                _ => rest.push(l),
            }
        }
        for l in rest {
            if let Some(free) = placed.iter_mut().find(|p| p.is_none()) {
                *free = Some(l);
            }
        }
        if self.connected && (placed != self.watch || !self.watch_sent) {
            for (i, (old, new)) in self.watch.iter().chain(std::iter::repeat(&None)).zip(placed.iter()).enumerate() {
                if old != new {
                    client.frames.remove(VideoKey::Line(i));
                }
            }
            session.requests.push(HostRequest::Send(ClientMsg::Watch { lines: placed.clone() }));
            self.watch = placed;
            self.watch_sent = true;
        }

        // Whoever was given control moves the pointer and the keys of what is shared.
        if !session.control_inbox.is_empty() {
            let steps = std::mem::take(&mut session.control_inbox);
            #[cfg(feature = "devices")]
            if session.controlled_by.is_some() && self.share.is_some() {
                if self.injector.is_none() {
                    match crate::screen::Injector::new(&session.share_target) {
                        Ok(i) => self.injector = Some(i),
                        Err(why) => {
                            session.notice(NoticeKind::Warning, why);
                            let _ = session.run("control.stop", &json!({}));
                        }
                    }
                }
                if let Some(injector) = &mut self.injector {
                    for step in &steps {
                        injector.apply(step);
                    }
                }
            }
            #[cfg(not(feature = "devices"))]
            let _ = steps;
        }

        if let Some(why) = failed {
            session.notice(NoticeKind::Warning, why.clone());
            // A missing microphone or speaker is not the end of the media; a lost connection is.
            if !why.starts_with("No microphone") && !why.starts_with("No speakers") {
                self.stop();
                self.failed = true;
            }
        }
    }
}
