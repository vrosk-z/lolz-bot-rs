use std::collections::BTreeMap;

use lolz_bot::config::{
    Config, ConfigError, DEFAULT_DB_PATH, DEFAULT_LOLZ_API_BASE_URL, DEFAULT_TG_API_BASE_URL,
};

fn valid_map() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("ADMIN_ID".to_owned(), "12345".to_owned()),
        (
            "TG_BOT_TOKEN".to_owned(),
            "123456:tg-secret-token".to_owned(),
        ),
        ("LOLZ_API_TOKEN".to_owned(), "lolz-secret-token".to_owned()),
    ])
}

#[test]
fn loads_valid_configuration_with_defaults() {
    let config = Config::from_map(&valid_map()).expect("valid config");
    assert_eq!(config.admin_id, 12345);
    assert_eq!(config.db_path.to_str(), Some(DEFAULT_DB_PATH));
    assert_eq!(config.lolz_api_base_url, DEFAULT_LOLZ_API_BASE_URL);
    assert_eq!(config.tg_api_base_url, DEFAULT_TG_API_BASE_URL);
    assert_eq!(config.log_level, "info");
}

#[test]
fn debug_output_redacts_tokens() {
    let config = Config::from_map(&valid_map()).expect("valid config");
    let rendered = format!("{config:?}");
    assert!(!rendered.contains("tg-secret-token"));
    assert!(!rendered.contains("lolz-secret-token"));
    assert!(rendered.contains("<redacted>"));
}

#[test]
fn rejects_missing_and_invalid_values() {
    let mut map = valid_map();
    map.remove("ADMIN_ID");
    assert!(matches!(
        Config::from_map(&map),
        Err(ConfigError::Missing("ADMIN_ID"))
    ));

    let mut map = valid_map();
    map.insert("ADMIN_ID".to_owned(), "0".to_owned());
    assert!(matches!(
        Config::from_map(&map),
        Err(ConfigError::Invalid {
            variable: "ADMIN_ID",
            ..
        })
    ));

    let mut map = valid_map();
    map.insert("TG_BOT_TOKEN".to_owned(), "bad token".to_owned());
    assert!(matches!(
        Config::from_map(&map),
        Err(ConfigError::Invalid {
            variable: "TG_BOT_TOKEN",
            ..
        })
    ));

    let mut map = valid_map();
    map.insert(
        "LOLZ_API_BASE_URL".to_owned(),
        "ftp://example.com".to_owned(),
    );
    assert!(matches!(
        Config::from_map(&map),
        Err(ConfigError::Invalid {
            variable: "LOLZ_API_BASE_URL",
            ..
        })
    ));
}

#[test]
fn missing_or_malformed_env_file_is_an_error() {
    let missing = std::env::temp_dir().join("lolz-bot-missing-env-file");
    assert!(matches!(
        Config::load(Some(&missing)),
        Err(ConfigError::EnvFile)
    ));

    let dir = tempfile::tempdir().expect("temp dir");
    let malformed = dir.path().join("bad.env");
    std::fs::write(&malformed, "ADMIN_ID\n").expect("write malformed env");
    assert!(matches!(
        Config::load(Some(&malformed)),
        Err(ConfigError::EnvFile)
    ));
}

#[test]
fn custom_base_urls_are_trimmed() {
    let mut map = valid_map();
    map.insert(
        "LOLZ_API_BASE_URL".to_owned(),
        "http://127.0.0.1:9000/".to_owned(),
    );
    map.insert(
        "TG_API_BASE_URL".to_owned(),
        "http://127.0.0.1:9001/".to_owned(),
    );
    map.insert("DB_PATH".to_owned(), "/tmp/test.db".to_owned());
    let config = Config::from_map(&map).expect("valid config");
    assert_eq!(config.lolz_api_base_url, "http://127.0.0.1:9000");
    assert_eq!(config.tg_api_base_url, "http://127.0.0.1:9001");
    assert_eq!(config.db_path.to_str(), Some("/tmp/test.db"));
}

#[test]
fn rejects_plain_http_and_non_origin_base_urls() {
    let mut map = valid_map();
    map.insert(
        "LOLZ_API_BASE_URL".to_owned(),
        "http://example.com".to_owned(),
    );
    assert!(matches!(
        Config::from_map(&map),
        Err(ConfigError::Invalid {
            variable: "LOLZ_API_BASE_URL",
            ..
        })
    ));

    let mut map = valid_map();
    map.insert(
        "LOLZ_API_BASE_URL".to_owned(),
        "https://example.com/api?token=x".to_owned(),
    );
    assert!(matches!(
        Config::from_map(&map),
        Err(ConfigError::Invalid {
            variable: "LOLZ_API_BASE_URL",
            ..
        })
    ));

    let mut map = valid_map();
    map.insert(
        "LOLZ_API_BASE_URL".to_owned(),
        "http://127.0.0.1:18080".to_owned(),
    );
    assert!(Config::from_map(&map).is_ok());
}
