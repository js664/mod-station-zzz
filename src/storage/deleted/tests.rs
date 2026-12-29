use super::{
    Batch, HISTORY, LIMIT, collection, delete_tracked, fs, inspect, read, restore_from,
    skin_settings,
};
use anyhow::Result;

#[test]
fn deleted_file_restores_only_the_matching_variant_in_the_final_namespace() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = dir.path().join("Mods");
    let original = base.join("Robin/DISABLED_Example - 42");
    fs::create_dir_all(&original)?;
    fs::write(
        original.join(".modmanager.json"),
        r#"{"source":{"modId":12,"fileId":42,"fileName":"demo.zip","modName":"Example"}}"#,
    )?;
    let ini = "[Constants]\nglobal persist $look = 1\n[KeyChange]\nkey = Y\n";
    fs::write(original.join("skin.ini"), ini)?;
    fs::write(
        dir.path().join("d3dx_user.ini"),
        "$\\mods\\robin\\example - 42\\skin.ini\\look = 4\n",
    )?;
    let history = dir.path().join(HISTORY);
    let mut batch = Batch::new(&collection::Settings::default());
    let entry = inspect(&base, &original, false)?;
    delete_tracked(&base, &entry, &mut batch)?;
    batch.save_to(&history)?;
    assert!(!original.exists());
    assert_eq!(read(&history)?[0].count(), 2);
    let temp = dir.path().join("temp/content");
    fs::create_dir_all(&temp)?;
    fs::write(temp.join("skin.ini"), ini.replace("key = Y", "key = A"))?;
    for (a, l, f) in [("Belle", 12, 42), ("Robin", 13, 42), ("Robin", 12, 43)] {
        assert_eq!(restore_from(&history, a, l, f, &temp, &original)?, 0);
    }
    assert!(!temp.join(skin_settings::HELPER).exists());
    assert_eq!(
        restore_from(&history, "robin", 12, 42, &temp, &original)?,
        2
    );
    assert_eq!(fs::read_to_string(temp.join("skin.ini"))?, ini);
    let helper = fs::read_to_string(temp.join(skin_settings::HELPER))?;
    assert!(helper.contains("$\\mods\\robin\\example - 42\\skin.ini\\look = 4"));
    assert!(!helper.contains("temp"));
    assert!(!original.exists());
    Ok(())
}

#[test]
fn changed_folder_is_never_logged_and_opt_out_has_no_settings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Belle/DISABLED_Local");
    fs::create_dir_all(&path)?;
    fs::write(path.join("mod.ini"), "[KeyOne]\nkey = J\n")?;
    let mut settings = collection::Settings::default();
    assert!(!settings.skip_delete_confirmation && !settings.forget_deleted_settings);
    settings.forget_deleted_settings = true;
    let mut batch = Batch::new(&settings);
    let old = inspect(dir.path(), &path, false)?;
    fs::write(path.join("more.ini"), "more")?;
    assert!(delete_tracked(dir.path(), &old, &mut batch).is_err());
    assert!(path.exists() && batch.removed.is_empty());
    delete_tracked(dir.path(), &inspect(dir.path(), &path, false)?, &mut batch)?;
    let r = &batch.removed[0];
    assert!(r.look.is_none() && r.source.is_none());
    assert_eq!(r.agent, "Belle");
    Ok(())
}

#[test]
fn large_settings_are_skipped_and_damaged_history_does_not_block_installation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = dir.path().join("Mods");
    let path = base.join("Robin/Example");
    fs::create_dir_all(&path)?;
    let data: String = (0..1000).map(|i| format!("[Key{i}]\nkey = X\n")).collect();
    fs::write(path.join("mod.ini"), data)?;
    let batch = Batch::new(&collection::Settings::default());
    assert!(batch.capture(&inspect(&base, &path, false)?).look.is_none());
    let history = dir.path().join(HISTORY);
    fs::write(&history, "{")?;
    assert!(read(&history).is_err());
    assert_eq!(restore_from(&history, "Robin", 12, 42, &path, &path)?, 0);
    Ok(())
}

#[test]
fn bounded_history_shows_latest_deletion_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Wise/Demo");
    fs::create_dir_all(&path)?;
    fs::write(path.join("mod.ini"), "[KeyOne]\nkey = J\n")?;
    let entry = inspect(dir.path(), &path, false)?;
    let history = dir.path().join(HISTORY);
    let mut batch = Batch::default();
    for i in 0..LIMIT + 10 {
        let mut r = batch.capture(&entry);
        r.key = i.to_string();
        batch.removed(r);
    }
    batch.save_to(&history)?;
    let mut batch = Batch::default();
    let mut r = batch.capture(&entry);
    r.key = "15".into();
    batch.removed(r);
    batch.save_to(&history)?;
    let rows = read(&history)?;
    assert_eq!(rows.len(), LIMIT);
    assert_eq!(rows[0].key, "15");
    assert_eq!(rows.iter().filter(|r| r.key == "15").count(), 1);
    Ok(())
}
