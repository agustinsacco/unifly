use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use secrecy::SecretString;

use super::{Console, KeySource, PlannedProfile, Setup, Status, printable};
use crate::cli::args::CloudSetupArgs;
use crate::cli::commands::config_cmd::pending_secrets::tests::MemoryStore;
use crate::cli::error::CliError;
use crate::config::{
    Config, SecretStore, SecretStoreError, load_config_from, resolve_api_key, save_config_to,
};

const BASE: &str = "https://api.ui.com";

fn setup<'a>(args: &'a CloudSetupArgs, source: KeySource, key: &str) -> Setup<'a> {
    Setup {
        args,
        controller: BASE,
        site: None,
        source,
        key: SecretString::from(key),
    }
}

fn from_file(args: &CloudSetupArgs) -> Setup<'_> {
    setup(
        args,
        KeySource::File("/keys/site.key".into()),
        "fixture-key",
    )
}

fn from_stdin<'a>(args: &'a CloudSetupArgs, key: &str) -> Setup<'a> {
    setup(args, KeySource::Keyring, key)
}

fn consoles(all: &[(&str, &str)]) -> Vec<Console> {
    all.iter()
        .map(|(id, name)| Console {
            id: (*id).into(),
            name: (*name).into(),
        })
        .collect()
}

fn made(plan: &[PlannedProfile]) -> Vec<(&str, &str, Status)> {
    plan.iter()
        .map(|p| (p.console.id.as_str(), p.name.as_str(), p.status))
        .collect()
}

/// Plan and save one run against the config at `path`.
fn run(
    setup: &Setup,
    path: &Path,
    all: &[(&str, &str)],
    store: &dyn SecretStore,
) -> Result<Vec<PlannedProfile>, CliError> {
    let mut cfg = load_config_from(path)?;
    let plan = setup.plan(&cfg, consoles(all), &BTreeMap::new(), store)?;
    let default = setup.default_profile(&cfg, &plan)?;
    setup.save(path, &mut cfg, &plan, &default, store)?;
    Ok(plan)
}

fn config_in(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("config.toml")
}

#[test]
fn consoles_that_share_a_name_are_numbered_by_id_and_keep_their_names() {
    let args = CloudSetupArgs::default();
    let setup = from_file(&args);
    let dir = tempfile::tempdir().expect("tempdir");
    let path = config_in(&dir);
    let store = MemoryStore::default();

    let plan = run(&setup, &path, &[("m", "Home"), ("c", "Home!")], &store).expect("first");
    assert_eq!(
        made(&plan),
        [
            ("m", "home-2", Status::Created),
            ("c", "home", Status::Created)
        ]
    );

    // A console with a lower ID, and one renamed since, move nothing.
    let later = [("m", "Cottage"), ("c", "Home"), ("a", "Home")];
    let plan = run(&setup, &path, &later, &store).expect("second");
    assert_eq!(
        made(&plan),
        [
            ("m", "home-2", Status::Unchanged),
            ("c", "home", Status::Unchanged),
            ("a", "home-3", Status::Created)
        ]
    );
}

#[test]
fn a_rerun_keeps_what_the_user_set_since_and_writes_nothing() {
    let args = CloudSetupArgs::default();
    let setup = from_file(&args);
    let dir = tempfile::tempdir().expect("tempdir");
    let path = config_in(&dir);
    let store = MemoryStore::default();
    run(&setup, &path, &[("a", "Home")], &store).expect("first");
    let mut cfg = load_config_from(&path).expect("load");
    let home = cfg.profiles.get_mut("home").expect("home");
    home.site = "branch".into();
    home.timeout = Some(90);
    save_config_to(&path, &cfg).expect("save");
    let before = std::fs::read(&path).expect("read");
    let written = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .expect("time");

    let plan = run(&setup, &path, &[("a", "Home")], &store).expect("rerun");

    assert_eq!(made(&plan), [("a", "home", Status::Unchanged)]);
    assert_eq!(std::fs::read(&path).expect("read"), before);
    let now = std::fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .expect("time");
    assert_eq!(now, written, "the file was written again");
}

#[test]
fn a_key_from_stdin_reaches_only_the_keyring() {
    let args = CloudSetupArgs::default();
    let dir = tempfile::tempdir().expect("tempdir");
    let path = config_in(&dir);
    let store = MemoryStore::default();
    let all = [("a", "Home"), ("b", "Cottage")];

    run(&from_stdin(&args, "old-key"), &path, &all, &store).expect("first");
    for entry in ["home/api-key", "cottage/api-key"] {
        assert_eq!(store.secret(entry).as_deref(), Some("old-key"));
    }
    let saved = std::fs::read_to_string(&path).expect("config");
    assert!(
        !saved.contains("old-key") && !saved.contains("api_key"),
        "{saved}"
    );

    let plan = run(&from_stdin(&args, "old-key"), &path, &all, &store).expect("rerun");
    assert!(plan.iter().all(|p| p.status == Status::Unchanged));

    // Another key is another setup.
    let refused = run(&from_stdin(&args, "new-key"), &path, &all, &store);
    assert_eq!(refused.err().map(|error| error.exit_code()), Some(6));
    assert_eq!(store.secret("home/api-key").as_deref(), Some("old-key"));

    let args = CloudSetupArgs {
        replace: true,
        ..CloudSetupArgs::default()
    };
    let plan = run(&from_stdin(&args, "new-key"), &path, &all, &store).expect("replace");
    assert!(plan.iter().all(|p| p.status == Status::Replaced));
    assert_eq!(store.secret("home/api-key").as_deref(), Some("new-key"));
}

#[test]
fn a_config_that_cannot_be_saved_takes_the_key_back_out() {
    let args = CloudSetupArgs::default();
    let setup = from_stdin(&args, "fixture-key");
    let dir = tempfile::tempdir().expect("tempdir");
    let store = MemoryStore::default();
    let mut cfg = Config::default();
    let plan = setup
        .plan(&cfg, consoles(&[("a", "Home")]), &BTreeMap::new(), &store)
        .expect("plan");

    // A directory where the file goes.
    let saved = setup.save(dir.path(), &mut cfg, &plan, "home", &store);

    assert!(saved.is_err());
    assert_eq!(store.secret("home/api-key"), None);
}

/// A host without a keyring.
struct NoKeyring;

impl SecretStore for NoKeyring {
    fn get(&self, _key: &str) -> Result<Option<String>, SecretStoreError> {
        Err(SecretStoreError::Unavailable("no service".into()))
    }

    fn set(&self, _key: &str, _secret: &str) -> Result<(), SecretStoreError> {
        Err(SecretStoreError::Unavailable("no service".into()))
    }

    fn delete(&self, _key: &str) -> Result<(), SecretStoreError> {
        Ok(())
    }
}

#[test]
fn without_a_keyring_a_key_from_stdin_is_refused_and_not_written() {
    let args = CloudSetupArgs::default();
    let dir = tempfile::tempdir().expect("tempdir");
    let path = config_in(&dir);
    let error = run(
        &from_stdin(&args, "fixture-key"),
        &path,
        &[("a", "Home")],
        &NoKeyring,
    )
    .err()
    .expect("no keyring")
    .to_string();
    assert!(error.contains("--key-file"), "{error}");
    assert!(!error.contains("fixture-key"), "{error}");
    assert!(!path.exists());

    // A key file needs no keyring.
    run(&from_file(&args), &path, &[("a", "Home")], &NoKeyring).expect("key file");
}

#[test]
fn replacing_a_local_profile_drops_its_credentials() {
    let args = CloudSetupArgs {
        replace: true,
        ..CloudSetupArgs::default()
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let path = config_in(&dir);
    std::fs::write(
        &path,
        "default_profile = 'lab'\n[profiles.lab]\ncontroller = 'https://10.0.0.1'\n\
         [profiles.home]\ncontroller = 'https://10.0.0.2'\nauth_mode = 'hybrid'\n\
         api_key = 'lan-key'\nusername = 'admin'\npassword = 'lan-password'\ninsecure = true\n",
    )
    .expect("config");

    let store = MemoryStore::default();
    let plan = run(&from_file(&args), &path, &[("a", "Home")], &store).expect("replace");

    assert_eq!(made(&plan), [("a", "home", Status::Replaced)]);
    let cfg = load_config_from(&path).expect("load");
    assert_eq!(cfg.default_profile.as_deref(), Some("lab"));
    let home = &cfg.profiles["home"];
    assert_eq!(home.controller, BASE);
    assert_eq!((&home.api_key, &home.password), (&None, &None));
    assert_eq!(home.insecure, None);
    let error = resolve_api_key(home, "home").expect_err("the file is not there");
    assert!(error.to_string().contains("site.key"));
}

#[test]
fn suggested_commands_quote_what_consoles_are_called() {
    let args = CloudSetupArgs {
        default: Some("it's $(home)".into()),
        ..CloudSetupArgs::default()
    };
    let setup = from_file(&args);
    let names = BTreeMap::from([("a:1".to_owned(), "it's $(home)".to_owned())]);
    let plan = setup
        .plan(
            &Config::default(),
            consoles(&[("a:1", "`reboot`; $(reboot)")]),
            &names,
            &MemoryStore::default(),
        )
        .expect("plan");
    assert_eq!(
        setup.apply_command(&plan),
        "unifly config cloud-setup --key-file=/keys/site.key --console=a:1 \
         --name='a:1=it'\\''s $(home)' --default='it'\\''s $(home)'"
    );
}

#[test]
fn console_names_lose_the_characters_that_steer_a_terminal() {
    assert_eq!(
        printable("Ho\u{1b}[2Jme\r\n\u{202e}\u{200b}\u{9b}31m office"),
        "Ho[2Jme31m office"
    );
    assert_eq!(
        printable("Dom\u{16f} \u{6771}\u{4eac}"),
        "Dom\u{16f} \u{6771}\u{4eac}"
    );
}
