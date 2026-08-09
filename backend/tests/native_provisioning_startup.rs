use std::fs;

use tempfile::TempDir;

use knowledgeos_backend::{config::AppConfig, state::AppState};

#[test]
fn startup_exposes_stable_native_identity_without_creating_a_credential() {
    let root = TempDir::new().expect("root");
    let vault = root.path().join("vault");
    let state_root = root.path().join("state");
    fs::create_dir(&vault).expect("Vault");
    let mut config = AppConfig::for_test(&vault);
    config.state_root = state_root.clone();

    let first = AppState::initialize(config.clone()).expect("first startup");
    let first_resources = first
        .native_provisioning
        .expect("native provisioning should be prepared");
    let second = AppState::initialize(config).expect("second startup");
    let second_resources = second
        .native_provisioning
        .expect("native provisioning should remain prepared");

    assert_eq!(first_resources.vault_id(), second_resources.vault_id());
    assert_eq!(
        first_resources.provisioning_token_id(),
        second_resources.provisioning_token_id()
    );
    assert!(state_root.join("vault-identity.json").is_file());
    assert!(state_root.join("vault-identity.lock").is_file());
    assert!(state_root.join("keyring-write.lock").is_file());
}

#[test]
fn unavailable_state_disables_provisioning_without_blocking_markdown_startup() {
    let root = TempDir::new().expect("root");
    let vault = root.path().join("vault");
    let state_file = root.path().join("state-file");
    fs::create_dir(&vault).expect("Vault");
    fs::write(&state_file, b"not a directory").expect("state fixture");
    let mut config = AppConfig::for_test(&vault);
    config.state_root = state_file;

    let state = AppState::initialize(config).expect("Markdown startup should continue");

    assert!(state.native_provisioning.is_none());
    assert!(state.search_index.is_none());
}
