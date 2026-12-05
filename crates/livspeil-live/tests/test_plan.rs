// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `docs/desk-test-plan.md` names each case once: tests, commits and
//! owner reports refer to cases by their ids, so two rows with one id
//! would make those references point at either.

use std::collections::HashMap;

#[test]
fn every_case_id_is_used_once() {
    let plan = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/desk-test-plan.md"
    ))
    .expect("the test plan");
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut twice = Vec::new();
    for (n, line) in plan.lines().enumerate() {
        let Some(id) = line
            .strip_prefix("| ")
            .and_then(|rest| rest.split_once(" |"))
            .map(|(id, _)| id.trim())
        else {
            continue;
        };
        // An id is a section letter and a number (T31, N78).
        let mut chars = id.chars();
        let letter = chars.next().is_some_and(|c| c.is_ascii_uppercase());
        let digits = chars.as_str();
        if !letter || digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Some(first) = seen.insert(id, n + 1) {
            twice.push(format!("{id}: lines {first} and {}", n + 1));
        }
    }
    assert!(seen.len() > 100, "the plan's rows were not found");
    assert!(twice.is_empty(), "ids used twice:\n{}", twice.join("\n"));
}
