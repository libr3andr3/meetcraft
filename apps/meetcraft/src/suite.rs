// SPDX-FileCopyrightText: MeetCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The suite's other apps on this computer: which are installed, and starting one.

use meetcraft_ui_egui::SuiteApp;
use std::path::PathBuf;

/// The apps MeetCraft knows how to work with. Nothing outside this list is ever started.
const KNOWN: &[(&str, &str, &str)] = &[
    ("mailcraft", "MailCraft", "Mail, calendar and contacts: invitations go here"),
    ("wordcraft", "WordCraft", "Writing and document design"),
    ("gridcraft", "GridCraft", "Spreadsheets and data"),
    ("deckcraft", "DeckCraft", "Presentations and slide shows"),
    ("pdfcraft", "PdfCraft", "Reading, organizing and protecting PDFs"),
    ("notecraft", "NoteCraft", "Notes, notebooks and canvas pages"),
    ("figcraft", "FigCraft", "Interface design and prototyping"),
    ("designcraft", "DesignCraft", "Page layout and publishing"),
    ("photocraft", "PhotoCraft", "Image editing"),
    ("vectorcraft", "VectorCraft", "Vector illustration"),
    ("filmcraft", "FilmCraft", "Video editing, color and sound"),
    ("soundcraft", "SoundCraft", "Recording, editing and mixing audio"),
    ("effectcraft", "EffectCraft", "Motion graphics and visual effects"),
    ("cadcraft", "CADCraft", "Computer-aided design and drafting"),
    ("solidcraft", "SolidCraft", "Parametric 3D CAD"),
];

fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(program)).find(|p| p.is_file())
}

pub fn installed() -> Vec<SuiteApp> {
    KNOWN
        .iter()
        .filter(|(program, _, _)| find(program).is_some())
        .map(|(program, name, tagline)| SuiteApp { name: name.to_string(), tagline: tagline.to_string(), program: program.to_string() })
        .collect()
}

/// Start one of the known apps. The arguments are passed as they are, never through a shell.
pub fn launch(program: &str, args: &[String]) -> Result<String, String> {
    let (_, name, _) = KNOWN.iter().find(|(p, _, _)| *p == program).ok_or_else(|| format!("{program} is not an app MeetCraft works with."))?;
    let path = find(program).ok_or_else(|| format!("{name} is not installed on this computer."))?;
    std::process::Command::new(path)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("{name} couldn't be started: {e}"))?;
    Ok(format!("Opened {name}."))
}
