use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::{TempDir, tempdir};

const OLD: &str = "[TextureOverrideFace]\nhash=6cfb2498\nmatch_first_index=7182\n";
const CURRENT: &str = "[TextureOverrideFace]\nhash=2414f4b9\nmatch_first_index=7398\n";

fn fixture() -> TempDir {
    let dir = tempdir().unwrap();
    let folder = dir.path().join("input/Avatar/DISABLED_Example");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("face.ini"), OLD).unwrap();
    dir
}

fn run(source: &Path, destination: &Path, tag: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fixture-runner"))
        .arg("--source")
        .arg(source)
        .arg("--lab")
        .arg(destination)
        .arg("--tag")
        .arg(tag)
        .env("MODSTATION_MODS", source)
        .env("REPAIR_HISTORY", source)
        .output()
        .unwrap()
}

fn rejected(tmp: &Path) {
    let out = run(&tmp.join("input"), &tmp.join("lab"), "trial");
    assert!(!out.status.success());
    assert!(!tmp.join("lab").exists());
    assert!(!tmp.join("input/Repairs").exists());
}

#[test]
fn actual_repair_noop_repeat_and_exact_rollback() {
    let tmp = fixture();
    let base = tmp.path();
    let lab = base.join("new lab");
    let source = base.join("input");
    let original = source.join("Avatar/DISABLED_Example/face.ini");
    let permissions = fs::metadata(&original).unwrap().permissions();
    let mut readonly = permissions.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&original, readonly).unwrap();
    let active = source.join("Avatar/Current");
    fs::create_dir_all(&active).unwrap();
    fs::write(active.join("current.ini"), CURRENT).unwrap();
    let out = run(&source, &lab, "batch");
    assert!(fs::metadata(&original).unwrap().permissions().readonly());
    fs::set_permissions(&original, permissions).unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read_to_string(&original).unwrap(), OLD);
    assert_eq!(
        fs::read_to_string(lab.join("Mods/Avatar/DISABLED_Example/face.ini")).unwrap(),
        OLD
    );
    assert!(!source.join("Repairs").exists());
    let doc: Value = serde_json::from_slice(&fs::read(lab.join("evidence.json")).unwrap()).unwrap();
    for field in [
        "passed",
        "originals_unchanged",
        "repeat_unchanged",
        "rollback_exact",
    ] {
        assert_eq!(doc[field], true);
    }
    assert_eq!(doc["source_before"], doc["source_after"]);
    assert_eq!(doc["source_before"], doc["copies"]["initial"]);
    assert_eq!(doc["copies"]["first"], doc["copies"]["repeat"]);
    assert_eq!(doc["copies"]["rollback"], doc["source_before"]);
    let sample = &doc["outfits"]["Avatar/DISABLED_Example"];
    assert_eq!(sample["first"]["fixes"], 2);
    assert_eq!(sample["repeat"]["fixes"], 0);
    assert_eq!(sample["rollback"]["attempts"].as_array().unwrap().len(), 1);
    let unchanged = &doc["outfits"]["Avatar/Current"];
    assert_eq!(unchanged["first"]["fixes"], 0);
    assert_eq!(
        unchanged["rollback"]["attempts"].as_array().unwrap().len(),
        0
    );
    let path = lab.join(sample["first"]["report"].as_str().unwrap());
    let snapshot = path.parent().unwrap();
    assert_eq!(
        fs::read_to_string(snapshot.join("before/face.ini")).unwrap(),
        OLD
    );
    assert_eq!(
        fs::read_to_string(snapshot.join("after/face.ini")).unwrap(),
        CURRENT
    );
    assert!(snapshot.join("restored").exists());
    let tsv = fs::read_to_string(lab.join("batch.tsv")).unwrap();
    assert_eq!(tsv.lines().count(), 2);
    for line in tsv.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(fields.len(), 8);
        assert!(fields[7].starts_with("batch/Repairs/Avatar/mod-"));
        assert!(lab.join(fields[7]).is_file());
    }
}

#[test]
fn refuses_existing_or_nested_destination() {
    let tmp = fixture();
    let source = tmp.path().join("input");
    let output = tmp.path().join("existing");
    fs::create_dir(&output).unwrap();
    assert!(!run(&source, &output, "trial").status.success());
    assert_eq!(fs::read_dir(output).unwrap().count(), 0);
    let nested = source.join("Avatar/nested");
    assert!(!run(&source, &nested, "trial").status.success());
    assert!(!nested.exists());
}

#[test]
fn rejects_aliasing_histories_and_unsafe_tags() {
    let tmp = fixture();
    let source = tmp.path().join("input");
    for tag in ["../other", "Mods", "con", "unsafe:stream"] {
        assert!(!run(&source, &tmp.path().join("lab"), tag).status.success());
    }
    let alias = source.join("Avatar/Example");
    fs::create_dir(&alias).unwrap();
    fs::write(alias.join("face.ini"), OLD).unwrap();
    rejected(tmp.path());
}

#[test]
fn refuses_file_links() {
    let tmp = fixture();
    let external = tmp.path().join("external.txt");
    fs::write(&external, b"unchanged").unwrap();
    fs::hard_link(
        &external,
        tmp.path().join("input/Avatar/DISABLED_Example/link.txt"),
    )
    .unwrap();
    rejected(tmp.path());
    assert_eq!(fs::read_to_string(&external).unwrap(), "unchanged");
}

#[cfg(any(windows, unix))]
#[test]
fn refuses_linked_directory_and_linked_ancestor() {
    #[cfg(unix)]
    use std::os::unix::fs::symlink as link_dir;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_dir as link_dir;
    let tmp = fixture();
    let real = tmp.path().join("input");
    let link = tmp.path().join("link");
    let result = link_dir(&real, &link);
    #[cfg(windows)]
    if result
        .as_ref()
        .is_err_and(|e| e.raw_os_error() == Some(1314))
    {
        eprintln!("Windows did not grant symbolic link creation. The hard link test still runs.");
        return;
    }
    result.unwrap();
    assert!(
        !run(&link, &tmp.path().join("lab"), "trial")
            .status
            .success()
    );
    link_dir(&real, real.join("Avatar/DISABLED_Example/nested")).unwrap();
    rejected(tmp.path());
}

#[test]
fn generated_vertex_file_kept_in_history_but_removed_from_copy() {
    let tmp = fixture();
    let source = tmp.path().join("input");
    let package = source.join("Avatar/DISABLED_Example");
    let lab = tmp.path().join("lab");
    let ini = "[TextureOverrideFaceTexcoord]\nhash=04cc2dfd\nvb1=ResourceFaceTexcoord\n\
             [ResourceFaceTexcoord]\nstride=36\nfilename=t.buf\n\
             [ResourceFacePosition]\nstride=40\nfilename=p.buf\n\
             [ResourceFaceBlend]\nstride=32\nfilename=b.buf\n";
    fs::write(package.join("face.ini"), ini).unwrap();
    let mut uv = [7u8; 36];
    uv[0] = 255;
    fs::write(package.join("t.buf"), uv).unwrap();
    fs::write(package.join("p.buf"), [0u8; 40]).unwrap();
    fs::write(package.join("b.buf"), [0u8; 32]).unwrap();
    let out = run(&source, &lab, "trial");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&fs::read(lab.join("evidence.json")).unwrap()).unwrap();
    let sample = &doc["outfits"]["Avatar/DISABLED_Example"];
    let first = lab.join(sample["first"]["report"].as_str().unwrap());
    let created = first.parent().unwrap().join("created");
    let generated = fs::read_dir(created).unwrap().next().unwrap().unwrap();
    let bytes = fs::read(generated.path()).unwrap();
    assert_eq!(bytes.len(), 48);
    assert_eq!(&bytes[16..], &uv[4..]);
    let restored = lab.join("Mods/Avatar/DISABLED_Example");
    assert!(!restored.join(generated.file_name()).exists());
    assert_eq!(fs::read(restored.join("t.buf")).unwrap(), uv);
    assert_eq!(fs::read_to_string(restored.join("face.ini")).unwrap(), ini);
    assert_eq!(doc["originals_unchanged"], true);
    assert_eq!(doc["rollback_exact"], true);
}

#[test]
fn refuses_unsafe_resource_paths() {
    let tmp = fixture();
    let ini = tmp.path().join("input/Avatar/DISABLED_Example/face.ini");
    for name in [
        r"..\outside.buf",
        r"C:\outside.buf",
        r"\\example\share\asset.buf",
        "/absolute.ib",
        "a.buf:stream",
        "nul.buf",
        "https://example.invalid/asset.dds",
    ] {
        fs::write(&ini, format!("{OLD}[ResourceFace]\nfilename={name}\n")).unwrap();
        rejected(tmp.path());
    }
}

#[test]
fn refuses_non_avatar_data() {
    let tmp = fixture();
    let package = tmp.path().join("input/Avatar/DISABLED_Example");
    fs::write(package.join("face.ini"), "[KeyGlobal]\nkey=K").unwrap();
    rejected(tmp.path());
    fs::write(package.join("face.ini"), OLD).unwrap();
    fs::write(package.join("plugin.dll"), b"dummy").unwrap();
    rejected(tmp.path());
}

#[test]
fn refuses_game_markers_on_either_side() {
    let tmp = fixture();
    let source = tmp.path().join("input");
    let parent = tmp.path().join("marked");
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join("d3dx.ini"), b"dummy").unwrap();
    assert!(!run(&source, &parent.join("lab"), "trial").status.success());
    assert!(!parent.join("lab").exists());
    fs::write(tmp.path().join("d3dx.ini"), b"dummy").unwrap();
    rejected(tmp.path());
}
