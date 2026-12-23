// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use meetcraft_model::*;

#[test]
fn meeting_ids_read_and_show() {
    assert_eq!(format_meeting_id("1234567890"), "123 456 7890");
    assert_eq!(normalize_meeting_id("123 456 7890").as_deref(), Some("1234567890"));
    assert_eq!(normalize_meeting_id("123-456-789").as_deref(), Some("123456789"));
    assert_eq!(normalize_meeting_id("12345"), None);
    assert_eq!(normalize_meeting_id("123456789a"), None);
}

#[test]
fn join_links_round_trip() {
    let l = parse_join_link("meetcraft://node.example.org:7400/j/1234567890?pwd=ab12CD").unwrap();
    assert_eq!((l.server.as_str(), l.meeting.as_str(), l.passcode.as_str(), l.secure), ("node.example.org:7400", "1234567890", "ab12CD", false));
    assert_eq!(parse_join_link(&l.to_url()), Some(l.clone()));
    assert_eq!(l.ws_url(), "ws://node.example.org:7400/ws");
    assert!(parse_join_link("https://meet.example.org/j/123 456 7890").unwrap().secure);
    for bad in
        ["", "zoom://x/j/1234567890", "meetcraft:///j/1234567890", "meetcraft://a b/j/1234567890", "meetcraft://x/1234567890", "meetcraft://x/j/12"]
    {
        assert_eq!(parse_join_link(bad), None, "{bad}");
    }
}

#[test]
fn names_and_text_are_cleaned() {
    assert_eq!(clean_name("  Ada\u{7} Lovelace \n").as_deref(), Some("Ada Lovelace"));
    assert_eq!(clean_name(" \t "), None);
    assert_eq!(clean_name(&"x".repeat(500)).unwrap().chars().count(), MAX_NAME_CHARS);
    assert_eq!(clean_text("héllo\u{0}\nthere", 6), "héllo");
    assert_eq!(initials("ada lovelace"), "AL");
    assert_eq!(initials("Ada Augusta Lovelace"), "AL");
    assert_eq!(initials("ada"), "A");
    assert_eq!(initials(""), "?");
}

#[test]
fn a_scheduled_meeting_is_a_calendar_file() {
    let link = parse_join_link("meetcraft://node.example.org:7400/j/1234567890?pwd=ab12CD").unwrap();
    let m = ScheduledMeeting {
        topic: "Weekly; sync, with a very long title that goes well past the seventy-five bytes a line may have".into(),
        start: 1_798_000_200, // 2026-12-23T04:30:00Z
        minutes: 45,
        link,
        organizer_name: "Ada".into(),
        organizer_email: "ada@example.org".into(),
        attendees: vec!["bob@example.org".into()],
        web: None,
    };
    let ics = m.to_ics(1_797_900_000);
    assert!(ics.starts_with("BEGIN:VCALENDAR\r\n"));
    assert!(ics.contains("METHOD:REQUEST\r\n"));
    assert!(ics.contains("DTSTART:20261223T043000Z\r\n"), "{ics}");
    assert!(ics.contains("DTEND:20261223T051500Z\r\n"));
    assert!(ics.contains("SUMMARY:Weekly\\; sync\\, with"));
    let unfolded = ics.replace("\r\n ", "");
    assert!(unfolded.contains("ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:bob@example.org\r\n"));
    assert!(unfolded.contains("ORGANIZER;CN=\"Ada\":mailto:ada@example.org\r\n"));
    assert!(ics.lines().all(|l| l.len() <= 75), "a line is longer than 75 bytes");
    assert!(ics.ends_with("END:VCALENDAR\r\n"));
}

#[test]
fn an_invitation_names_only_addresses_that_help() {
    let link = parse_join_link("meetcraft://192.168.1.5:7400/j/1234567890?pwd=ab12CD").unwrap();
    // The same computer on both doors: both links.
    let same = invite_text("Ada", "Sync", &link, Some("https://192.168.1.5:7443"));
    assert!(same.contains("https://192.168.1.5:7443/j/1234567890?pwd=ab12CD") && same.contains("meetcraft://192.168.1.5:7400/"));
    // A public name in front: nothing of the private address goes out.
    let public = invite_text("Ada", "Sync", &link, Some("https://meet.example.org"));
    assert!(public.contains("https://meet.example.org/j/1234567890?pwd=ab12CD") && !public.contains("192.168"), "{public}");
    let m = ScheduledMeeting {
        topic: "Sync".into(),
        start: 1_798_000_200,
        minutes: 30,
        link,
        organizer_name: "Ada".into(),
        organizer_email: String::new(),
        attendees: Vec::new(),
        web: Some("https://meet.example.org".into()),
    };
    let ics = m.to_ics(1_797_900_000).replace("\r\n ", "");
    assert!(ics.contains("URL:https://meet.example.org/j/1234567890?pwd=ab12CD\r\n") && !ics.contains("192.168"), "{ics}");
}
