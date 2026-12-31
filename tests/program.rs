use std::path::Path;
use std::process::Command;

use lines::{Value, json};

#[test]
fn each_answer_and_each_error_is_one_value() {
    let folder = std::env::temp_dir().join(format!("needs-program-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let call = |words: &str| -> (bool, Value) {
        let mut call = Command::new(env!("CARGO_BIN_EXE_needs"));
        call.env("LINES_CACHE", folder.join("cache")).env("LINES_KEYS", folder.join("keys"));
        let file = (!words.is_empty()).then(|| folder.join("file"));
        let done = call.args(file).args(words.split_whitespace()).output().unwrap();
        let said = String::from_utf8(done.stdout).unwrap();
        (done.status.success(), said.parse().unwrap_or_else(|_| panic!("{words}: {said}")))
    };
    let (done, help) = call("");
    assert_eq!(help["ed25519"], "archive_only");
    assert_eq!(call("key ann"), (false, json!({"error":"pqc_activation_required","authority":[],"retry":false})));
    assert!(!folder.join("keys").exists() && !folder.join("file").exists());
    assert!(done && help["calls"].is_array() && help["argv"][0] == "needs", "{help}");
    for (words, wanted) in [
        ("add product p by ann gives x cost=5", json!({"added":1})),
        (
            "find x",
            json!({"count":1,"found":[{"by":"ann","cost":5,"gives":["x"],"kind":"product","level":"claimed","name":"p"}]}),
        ),
        ("diff product q by bob gives y", json!({})),
    ] {
        assert_eq!(call(words), (true, wanted), "{words}");
    }
    for (words, code) in [
        ("nothing", "no_tool"),
        ("why", "no_argument"),
        ("why q", "refused"),
        ("add wrong", "refused"),
        ("forget x", "no_such_text"),
    ] {
        let (done, said) = call(words);
        assert!(!done && said["error"] == code, "{words}: {said}");
    }
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn nothing_here_prints() {
    // Only tests print, their measurements.
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let library = std::fs::read_to_string(source.join("lib.rs")).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let is_test = library.contains(&format!("#[cfg(test)]\nmod {name};"));
        let used = text.split("#[test]").next().unwrap();
        assert!(is_test || !used.contains("println!("), "{path:?} prints beside `lines`");
    }
}
