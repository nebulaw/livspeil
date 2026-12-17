// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Versions, candidates and where releases stand (D108), next to the
//! releases made before them.

mod common;

use std::fs;
use std::sync::Barrier;

use common::{COMMIT, Home, NOW, eden};
use livspeil_release::{MANIFEST_FILE, ReleaseError, Standing, VERDICT_FILE};

const REJECTED: &str =
    "verdict = \"rejected\"\ndate = \"2026-12-18T09:00:00Z\"\nreason = \"feh flickers\"\n";
const APPROVED: &str = "verdict = \"approved\"\ndate = \"2026-12-18T09:00:00Z\"\n";

#[test]
fn r30_releases_made_before_versions_list_update_and_roll_back() {
    let home = Home::new();
    let first = home.old_release("01:00", "v0.1.0");
    let second = home.old_release("05:00", "v0.1.1");
    assert_eq!(first.manifest.title(), "Livspeil 0.1.0");
    assert_eq!(second.manifest.title(), "Livspeil 0.1.1");
    assert_eq!(home.store.standing(&second), Standing::Approved);
    assert_eq!(home.store.releases(), [first.clone(), second.clone()]);

    assert_eq!(home.store.update().unwrap().to, second.id());
    let new = home.build("09:00", "0.1.2");
    assert_eq!(home.store.offer(&second).unwrap(), new);
    assert_eq!(home.store.update().unwrap().to, new.id());
    assert_eq!(home.store.rollback().unwrap().to, second.id());
    assert_eq!(home.store.rollback().unwrap().to, first.id());
    assert!(matches!(
        home.store.rollback(),
        Err(ReleaseError::Oldest(id)) if id == first.id()
    ));
}

/// The manifest as v0.1.0 and v0.1.1 declare it, copied from those tags: the
/// `livspeil` installed then reads the stores of today with it.
mod before {
    #[derive(serde::Deserialize)]
    #[allow(dead_code)]
    pub struct Manifest {
        pub id: String,
        pub commit: String,
        #[serde(default)]
        pub tag: Option<String>,
        pub date: String,
        #[serde(default)]
        pub previous: Option<String>,
        #[serde(default)]
        pub dirty: bool,
        #[serde(default)]
        pub changes: Vec<String>,
    }
}

#[test]
fn r31_a_livspeil_from_before_versions_reads_the_new_manifests() {
    let home = Home::new();
    home.old_release("05:00", "v0.1.1");
    let mut manifest = home.candidate("09:00", &eden("0.1.2"), COMMIT);
    manifest.source = Some("/home/owner/livspeil".into());
    let new = home.install(manifest).unwrap().release;
    let text = fs::read_to_string(new.dir.join(MANIFEST_FILE)).unwrap();
    assert!(text.contains("candidate = 1"), "{text}");
    let old: before::Manifest = toml::from_str(&text).unwrap();
    assert_eq!(old.id, new.id());
    assert_eq!(old.commit, COMMIT);
    assert_eq!(old.tag, None);
    assert_eq!(old.date, new.manifest.date);
    assert_eq!(old.changes, ["a change"]);
}

#[test]
fn r32_candidates_count_up_within_their_version() {
    let home = Home::new();
    let title = |time, version| home.build(time, version).manifest.title();
    assert_eq!(title("09:00", "0.1.2"), "Eden 0.1.2, candidate 1");
    let second = home.build("10:00", "0.1.2");
    assert_eq!(second.manifest.candidate, Some(2));
    home.write_verdict(&second, REJECTED);
    assert_eq!(
        title("11:00", "0.1.2"),
        "Eden 0.1.2, candidate 3",
        "a rejected candidate keeps its number"
    );
    assert_eq!(title("12:00", "0.2.0"), "Eden 0.2.0, candidate 1");
}

#[test]
fn r32b_two_installs_at_once_get_two_numbers() {
    let home = Home::new();
    let start = Barrier::new(4);
    let mut numbers: Vec<u32> = std::thread::scope(|scope| {
        let installs: Vec<_> = (0..4)
            .map(|n| {
                let (home, start) = (&home, &start);
                scope.spawn(move || {
                    let commit = COMMIT.replace('6', &n.to_string());
                    let manifest = home.candidate("09:00", &eden("0.1.2"), &commit);
                    start.wait();
                    home.install(manifest).unwrap().release.manifest.candidate
                })
            })
            .collect();
        installs
            .into_iter()
            .map(|install| install.join().unwrap().unwrap())
            .collect()
    });
    numbers.sort_unstable();
    assert_eq!(numbers, [1, 2, 3, 4]);
}

#[test]
fn r33_an_approved_version_takes_no_more_candidates() {
    let home = Home::new();
    let old = home.old_release("05:00", "v0.1.1");
    let approved = home.build("09:00", "0.1.2");
    home.write_verdict(&approved, APPROVED);
    assert_eq!(home.store.standing(&approved), Standing::Approved);
    for (version, by) in [("0.1.1", &old), ("0.1.2", &approved)] {
        let error = home
            .install(home.candidate("10:00", &eden(version), COMMIT))
            .unwrap_err();
        assert!(
            matches!(&error, ReleaseError::VersionApproved { id, .. } if id == by.id()),
            "{error}"
        );
        assert!(error.to_string().contains("release bump"), "{error}");
    }
    assert_eq!(home.store.releases().len(), 2, "nothing was installed");
    assert_eq!(home.build("10:00", "0.1.3").manifest.candidate, Some(1));
}

#[test]
fn r34_nothing_leads_to_a_rejected_release() {
    let home = Home::new();
    let old = home.old_release("05:00", "v0.1.1");
    home.store.update().unwrap();
    let first = home.build("09:00", "0.1.2");
    let manifest = fs::read(first.dir.join(MANIFEST_FILE)).unwrap();
    home.write_verdict(&first, REJECTED);
    assert!(matches!(
        home.store.standing(&first),
        Standing::Rejected(why) if why.to_string() == "feh flickers"
    ));
    assert_eq!(home.store.offer(&old), None);
    assert_eq!(home.store.update().unwrap().to, old.id());
    // Live offered it before it was rejected, and the owner answers now.
    let error = home.store.make_current(first.id()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Eden 0.1.2, candidate 1 was rejected: feh flickers"
    );
    // The next candidate is offered, and rolls back past the rejected one.
    let second = home.build("10:00", "0.1.2");
    assert_eq!(home.store.offer(&old).unwrap(), second);
    home.store.update().unwrap();
    assert_eq!(home.store.rollback().unwrap().to, old.id());
    assert_eq!(
        fs::read(first.dir.join(MANIFEST_FILE)).unwrap(),
        manifest,
        "the manifest stays as built"
    );
}

#[test]
fn r34b_with_every_release_rejected_update_says_so() {
    let home = Home::new();
    let only = home.build("09:00", "0.1.2");
    home.write_verdict(&only, REJECTED);
    assert!(matches!(
        home.store.update(),
        Err(ReleaseError::NothingOffered)
    ));
    assert_eq!(home.store.current().as_deref(), Some(only.id()));
}

#[test]
fn r35_a_verdict_that_does_not_read_is_neither_offered_nor_hidden() {
    let home = Home::new();
    let old = home.old_release("05:00", "v0.1.1");
    home.store.update().unwrap();
    let new = home.build("09:00", "0.1.2");
    let path = new.dir.join(VERDICT_FILE);
    let halves: [&[u8]; 5] = [
        b"",
        &REJECTED.as_bytes()[..30],
        b"\xff\xfe\x00garbage",
        b"verdict = \"\x1b]0;title\x07\"",
        &[b'a'; 64 * 1024],
    ];
    for half in halves {
        fs::write(&path, half).unwrap();
        let Standing::Unreadable(why) = home.store.standing(&new) else {
            panic!("{half:?} read");
        };
        assert!(!why.chars().any(char::is_control), "{why:?}");
        assert_eq!(home.store.releases().len(), 2, "still listed");
        assert_eq!(home.store.offer(&old), None);
        assert_eq!(home.store.update().unwrap().to, old.id());
        assert!(matches!(
            home.store.make_current(new.id()),
            Err(ReleaseError::Verdict { .. })
        ));
        assert!(matches!(
            home.install(home.candidate("10:00", &eden("0.1.2"), COMMIT)),
            Err(ReleaseError::Verdict { .. })
        ));
    }
    // Something other than a file in its place never blocks the reader.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(matches!(home.store.standing(&new), Standing::Unreadable(_)));
    // Moved away, the release is a candidate again.
    fs::remove_dir(&path).unwrap();
    assert_eq!(home.store.standing(&new), Standing::Candidate);
}

#[test]
fn r35b_a_rollback_still_reaches_a_release_whose_verdict_does_not_read() {
    let home = Home::new();
    let old = home.old_release("05:00", "v0.1.1");
    let new = home.build("09:00", "0.1.2");
    home.store.update().unwrap();
    home.write_verdict(&old, "half a ver");
    assert_eq!(
        home.store.rollback().unwrap().from.as_deref(),
        Some(new.id())
    );
    assert_eq!(home.store.current().as_deref(), Some(old.id()));
}

#[test]
fn r36_the_first_start_of_a_release_is_kept() {
    let home = Home::new();
    let release = home.build("09:00", "0.1.2");
    assert!(!home.store.has_started(&release));
    home.store.record_start(&release, NOW).unwrap();
    home.store
        .record_start(&release, "2027-01-01T00:00:00Z")
        .unwrap();
    assert!(home.store.has_started(&release));
    let file = release.dir.join("started");
    assert_eq!(fs::read_to_string(&file).unwrap(), format!("{NOW}\n"));
    // A broken record is no evidence, and the next start writes it again.
    fs::write(&file, "2026-12").unwrap();
    assert!(!home.store.has_started(&release));
    home.store.record_start(&release, NOW).unwrap();
    assert!(home.store.has_started(&release));
}

#[test]
fn r37_going_back_leads_to_a_release_that_was_used() {
    let home = Home::new();
    let old = home.old_release("05:00", "v0.1.1");
    let used = home.build("08:00", "0.1.2");
    home.store.record_start(&used, NOW).unwrap();
    let untried = home.build("09:00", "0.1.2");
    home.build("10:00", "0.1.2");
    home.store.update().unwrap();
    // Past the candidate nobody started, to the one that ran.
    assert_eq!(home.store.rollback().unwrap().to, used.id());
    // The one passed over is not offered as if it were new.
    assert_eq!(home.store.offer(&used), None);
    assert!(home.store.skipped().contains(&untried.id().to_owned()));
    // Approved counts as used: the releases before D108 have no start record.
    assert_eq!(home.store.rollback().unwrap().to, old.id());
}

#[test]
fn r37b_with_none_used_before_it_going_back_is_to_the_one_before() {
    let home = Home::new();
    home.build("08:00", "0.1.2");
    let before = home.build("09:00", "0.1.2");
    home.build("10:00", "0.1.2");
    home.store.update().unwrap();
    assert_eq!(home.store.rollback().unwrap().to, before.id());
}
