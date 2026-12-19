//! Synthetic containers and document XML; the shape comes from the documented CC0 fixture.
#![cfg(feature = "freecad")]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::{Cursor, Write};

use dutchman_core::{read, Format, Report};
use zip::{write::SimpleFileOptions, ZipWriter};

fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn refusal(bytes: &[u8]) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("example.FCStd");
    std::fs::write(&path, bytes).unwrap();
    read(Format::FreeCadDocument, &path, &mut Report::default())
        .unwrap_err()
        .to_string()
}

#[test]
fn freecad_input_without_a_zip_names_the_missing_container() {
    let message = refusal(b"This is a synthetic plain text file.");
    assert!(message.contains("ZIP"), "{message}");
    assert!(message.contains("FreeCAD"), "{message}");
    assert!(message.contains("save"), "{message}");
    assert!(!message.contains("malformed"), "{message}");
}

#[test]
fn freecad_input_without_document_xml_names_the_missing_member() {
    let message = refusal(&archive(&[(
        "notes.txt",
        b"Synthetic ZIP without a document",
    )]));
    assert!(message.contains("Document.xml"), "{message}");
    assert!(message.contains("missing"), "{message}");
    assert!(message.contains("save"), "{message}");
    assert!(!message.contains("malformed"), "{message}");
}
