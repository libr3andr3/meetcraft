// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! MeetCraft's engine. A `Session` is one person's side of a meeting; every user-visible action
//! is a command in the registry (`commands()`), run by id through `Session::run`, by the window,
//! the shortcuts, the command line, the control channel and MCP alike. The engine does no I/O: it
//! asks its host for it (`HostRequest`) and is told what came back (`Session::apply`).

mod cmd;
mod session;
mod when;

pub use cmd::{CmdError, CommandSpec, command, commands};
pub use session::{HostRequest, Notice, NoticeKind, Reaction, Session, Settings, Stage};
pub use when::parse_when;
