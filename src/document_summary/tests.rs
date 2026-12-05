use super::{StructuredGenerator, generate_summary, parse_summary_value, section_excerpt};
use crate::document_map::{Section, build_outline};
use serde_json::Value;
use std::io;

#[test]
fn cache_checks_use_the_same_signature_and_section_version() {
    use super::document_signature;
    use super::store;
    use rusqlite::{Connection, params};

    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "PRAGMA foreign_keys = ON;
        CREATE TABLE documents (id INTEGER PRIMARY KEY, path TEXT NOT NULL);
        INSERT INTO documents VALUES (1, 'one.pdf');",
    )
    .unwrap();
    store::sql_setup(&db).unwrap();
    let pages = vec![(1, "First page".to_owned())];
    let signature = document_signature("one.pdf", &pages, &[]);
    assert!(!store::document_summary_is_current(&db, 1, &signature).unwrap());
    db.execute(
        "INSERT INTO navigation_document_summaries VALUES (?1, ?2, 'summary')",
        params![1, signature],
    )
    .unwrap();
    assert!(store::document_summary_is_current(&db, 1, &signature).unwrap());
    let modified = vec![(1, "First page expanded".to_owned())];
    let changed = document_signature("one.pdf", &modified, &[]);
    assert!(!store::document_summary_is_current(&db, 1, &changed).unwrap());

    let section = Section {
        chapter: 1,
        section: 2,
        title: "Overview".to_owned(),
        start_page: 1,
        end_page: 2,
    };
    assert!(!store::section_summary_is_current(&db, 1, &section).unwrap());
    db.execute(
        "INSERT INTO navigation_section_summaries
         (document_id, chapter, section, title, start_page, end_page, summary, excerpt_version)
         VALUES (1, 1, 2, 'Overview', 1, 2, 'summary', 0)",
        [],
    )
    .unwrap();
    assert!(!store::section_summary_is_current(&db, 1, &section).unwrap());
    db.execute(
        "UPDATE navigation_section_summaries SET excerpt_version=1",
        [],
    )
    .unwrap();
    assert!(store::section_summary_is_current(&db, 1, &section).unwrap());
    let renamed = Section {
        title: "Updated heading".to_owned(),
        ..section
    };
    assert!(!store::section_summary_is_current(&db, 1, &renamed).unwrap());
}

#[test]
fn navigation_summaries_validate_provider_independently() {
    use std::cell::Cell;
    struct FakeGenerator(Cell<usize>);
    impl StructuredGenerator for FakeGenerator {
        fn generate_json(&self, prompt: &str, schema: &str) -> io::Result<Value> {
            assert!(schema.contains("summary"));
            assert!(prompt.contains("vehicle"));
            let count = self.0.get();
            self.0.set(count + 1);
            if count == 0 {
                Ok(serde_json::json!({"summary": "Too short"}))
            } else {
                Ok(
                    serde_json::json!({"summary": "This document describes government vehicle operations and identifies operational responsibilities, maintenance reporting requirements, and relevant procedures used by authorized personnel."}),
                )
            }
        }
    }
    let fake = FakeGenerator(Cell::new(0));
    let result = generate_summary(&fake, "Summarize vehicle operations", 15).unwrap();
    assert!(result.is_some());
    assert_eq!(fake.0.get(), 2);
}

#[test]
fn same_page_sections_do_not_leak_into_each_other() {
    let pages = vec![
        (13, "CHAPTER 1\n1.1. Overview. Start of overview.\n1.2. Objective. Objectives are defined here.\n1.3. Principles. Important principles.".into()),
        (15, "CHAPTER 2\n2.1. Operations. First part.\n2.4. Customer Service Center. Real customer-service content.\n2.4.1. Detailed procedure.".into()),
        (17, "Continued details of customer service.\n2.27. Vehicle Abuse, Accidents, and Incident Maintenance. Accident procedures.".into()),
        (20, "CHAPTER 3\n3.1. Introduction. New chapter.".into()),
    ];
    let chapters = build_outline(&pages);
    let sections = &chapters[1].sections;
    let first = section_excerpt(&pages, &sections[0], Some(&sections[1])).unwrap();
    assert!(first.text.contains("First part"));
    assert!(!first.text.contains("Real customer-service"));
    let middle = section_excerpt(&pages, &sections[1], Some(&sections[2])).unwrap();
    assert!(middle.text.contains("Real customer-service content"));
    assert!(middle.text.contains("Continued details"));
    assert!(!middle.text.contains("First part"));
    assert!(!middle.text.contains("Accident procedures"));
    let last = section_excerpt(&pages, &sections[2], Some(&chapters[2].sections[0])).unwrap();
    assert!(last.text.contains("Accident procedures"));
    assert!(!last.text.contains("New chapter"));
}

#[test]
fn rejects_meta_responses_and_incomplete_summaries() {
    for summary in [
        "Provided a plain prose summary (58 words) describing the responsibilities and procedures covered in Section 1.13 according to the specified constraints.",
        "This section covers vehicle management responsibilities and operational procedures, including inspection standards, reporting responsibilities, and fleet accountability, as described in the...",
    ] {
        let data = serde_json::json!({ "summary": summary });
        assert!(parse_summary_value(&data, 15).is_err());
    }
}

#[test]
fn marks_bounded_excerpts_as_truncated() {
    let pages = vec![(
        1,
        format!("1.1. Overview. Introductory text.\n{}", "A".repeat(5000)),
    )];
    let section = Section {
        chapter: 1,
        section: 1,
        title: "Overview".into(),
        start_page: 1,
        end_page: 1,
    };
    let excerpt = section_excerpt(&pages, &section, None).unwrap();
    assert!(excerpt.truncated);
    assert!(excerpt.text.len() < pages[0].1.len());
}

#[test]
fn rejects_missing_section_heading_instead_of_reusing_page_prefix() {
    let pages = vec![(4, "Unrelated introductory material".to_string())];
    let section = Section {
        chapter: 1,
        section: 4,
        title: "Missing heading".into(),
        start_page: 4,
        end_page: 4,
    };
    assert!(section_excerpt(&pages, &section, None).is_none());
}
