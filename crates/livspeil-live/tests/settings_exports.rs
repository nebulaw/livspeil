// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Exports of the settings files, importing one and resetting everything,
//! with the files' real parsers (`docs/test-plan.md`, section S, S60 to
//! S64; `specs/desk.md` 5d, About). Every file is in a temporary folder,
//! never the owner's.

use std::path::{Path, PathBuf};

use jiff::civil::DateTime;
use livspeil_live::config::ConfigFiles;
use livspeil_live::settings_exports::{EXPORTS, ExportError, Exports, Made};
use livspeil_live::settings_store::SettingsStore;
use livspeil_settings::File;

/// The person's own files, with comments and keys the schema does not own.
const THEME: &str = "\
# My theme.
scheme = \"light\" # bright rooms
density = \"pro\"

[radii]
sm = 3
lg = 10 # not in Settings
";
const RULES: &str = "\
arrange_menu_delay = 1.5

# Terminals float.
[[rule]]
match = { app_id = \"foot\" }
state = \"floating\"
";
const KEYMAP: &str = "[bindings]\n\"ctrl-q\" = \"edit.undo\"\n";

struct Fx {
    dir: tempfile::TempDir,
    store: SettingsStore,
    exports: Exports,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().expect("a temporary folder");
    let files = ConfigFiles {
        ui: Some(dir.path().join("config/ui")),
        rules: Some(dir.path().join("config/desk/rules.toml")),
        seat: Some(dir.path().join("config/desk/seat.toml")),
    };
    let store = SettingsStore::new(files);
    let exports = Exports::new(store.clone(), dir.path().join("state").join(EXPORTS));
    Fx {
        dir,
        store,
        exports,
    }
}

impl Fx {
    fn put(&self, file: File, text: &str) {
        let path = self.store.path(file).expect("a path");
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
        std::fs::write(path, text).expect("the file");
    }

    fn text(&self, file: File) -> String {
        self.store.text_of(file).expect("readable")
    }

    fn mine(&self) {
        self.put(File::Theme, THEME);
        self.put(File::Rules, RULES);
        self.put(File::Keymap, KEYMAP);
    }

    /// Every file's text, by file.
    fn all(&self) -> Vec<String> {
        File::ALL.into_iter().map(|f| self.text(f)).collect()
    }

    fn exported(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(self.exports.folder())
            .map(|d| d.map(|e| e.expect("an entry").path()).collect())
            .unwrap_or_default();
        paths.sort();
        paths
    }
}

fn at(minute: i8) -> DateTime {
    DateTime::new(2027, 1, 1, 10, minute, 12, 0).expect("a time")
}

/// The texts an export holds, by the file's place in the settings folder.
fn tables(path: &Path) -> toml::Table {
    toml::from_str(&std::fs::read_to_string(path).expect("the export")).expect("TOML")
}

#[test]
fn s60_an_export_holds_every_file_as_it_is() {
    let f = fx();
    f.mine();
    let path = f.exports.export(Made::Export, at(30)).expect("exported");
    assert_eq!(
        path,
        f.exports.folder().join("settings-2027-01-01-103012.toml")
    );
    let tables = tables(&path);
    for file in File::ALL {
        let text = tables[file.path()]["text"].as_str().expect("its text");
        assert_eq!(text, f.text(file), "{} verbatim", file.path());
    }
    assert_eq!(tables["ui/motion.toml"]["text"].as_str(), Some(""));
    // Another in the same second takes another name.
    let again = f.exports.export(Made::Export, at(30)).expect("exported");
    assert!(again.ends_with("settings-2027-01-01-103012-2.toml"));
}

#[test]
fn s61_an_import_writes_every_file_after_a_backup() {
    let from = fx();
    from.mine();
    let export = from.exports.export(Made::Export, at(30)).expect("exported");
    let f = fx();
    f.put(File::Theme, "scheme = \"dark\"\n");
    let before = f.all();
    let backup = f.exports.import(&export, at(31)).expect("imported");
    assert_eq!(f.all(), from.all(), "every file as it was exported");
    assert!(backup.ends_with("settings-2027-01-01-103112-backup.toml"));
    // The backup undoes it.
    f.exports.import(&backup, at(32)).expect("undone");
    assert_eq!(f.all(), before);
}

#[test]
fn s62_an_export_with_a_bad_file_writes_nothing_and_names_it() {
    let f = fx();
    f.mine();
    let export = f.exports.export(Made::Export, at(30)).expect("exported");
    let mut tables = tables(&export);
    tables["ui/motion.toml"]["text"] = toml::Value::String("speed = -2\n".to_owned());
    let bad = f.dir.path().join("bad.toml");
    std::fs::write(&bad, toml::to_string(&tables).expect("TOML")).expect("written");
    f.put(File::Theme, "scheme = \"dark\"\n");
    let before = (f.all(), f.exported());
    let refused = f.exports.import(&bad, at(31));
    let Err(ExportError::Refused(words)) = refused else {
        panic!("not refused: {refused:?}");
    };
    assert!(words.contains("motion.toml"), "{words}");
    assert_eq!(
        (f.all(), f.exported()),
        before,
        "nothing written, no backup"
    );
    // A file that is no export says so.
    std::fs::write(&bad, "[\"ui/other.toml\"]\ntext = \"\"\n").expect("written");
    let refused = f.exports.import(&bad, at(31));
    assert!(
        matches!(&refused, Err(ExportError::NotAnExport { why, .. }) if why.contains("ui/other.toml")),
        "{refused:?}"
    );
    assert_eq!((f.all(), f.exported()), before);
}

#[test]
fn s63_resetting_everything_keeps_what_settings_does_not_own() {
    let f = fx();
    f.mine();
    let before = f.all();
    let backup = f.exports.reset_all(at(30)).expect("reset");
    assert_eq!(
        f.text(File::Theme),
        "# My theme.\n\n[radii]\nlg = 10 # not in Settings\n"
    );
    assert_eq!(f.text(File::Rules), "", "no rules, no delay");
    assert_eq!(f.text(File::Keymap), "", "no shortcuts of the person's");
    assert!(backup.ends_with("settings-2027-01-01-103012-backup.toml"));
    f.exports.import(&backup, at(31)).expect("undone");
    assert_eq!(f.all(), before);
}

#[test]
fn s63_a_file_with_a_mistake_refuses_a_reset() {
    let f = fx();
    f.mine();
    f.put(File::Motion, "speed = \"fast\"\n");
    let before = f.all();
    let refused = f.exports.reset_all(at(30));
    assert!(
        matches!(&refused, Err(ExportError::Store(e)) if e.to_string().contains("motion.toml")),
        "{refused:?}"
    );
    assert_eq!((f.all(), f.exported()), (before, Vec::new()));
}

#[test]
fn s64_the_exports_are_listed_newest_first_backups_marked() {
    let f = fx();
    assert!(f.exports.list().is_empty(), "no folder yet");
    f.mine();
    let first = f.exports.export(Made::Export, at(30)).expect("exported");
    let reset = f.exports.reset_all(at(31)).expect("reset");
    let listed = f.exports.list();
    let shown: Vec<(&Path, Made, String)> = listed
        .iter()
        .map(|s| (s.path.as_path(), s.made, s.title()))
        .collect();
    assert_eq!(
        shown,
        [
            (
                reset.as_path(),
                Made::Backup,
                "1 Jan 2027, 10:31".to_owned()
            ),
            (
                first.as_path(),
                Made::Export,
                "1 Jan 2027, 10:30".to_owned()
            ),
        ]
    );
}
