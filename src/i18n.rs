//! Locale selection. Translations live in `locales/app.yml` and are compiled
//! into the binary by `rust-i18n`.

/// Picks the interface language from the environment, like gettext:
/// `RMIDITOOL_LANG`, then each entry of `LANGUAGE` (colon-separated, in order
/// of preference), then `LC_ALL`, `LC_MESSAGES` and `LANG`.
/// The first translated language wins; English is the fallback.
pub fn init() {
    let available = rust_i18n::available_locales!();
    let env = |var: &str| std::env::var(var).unwrap_or_default();

    let mut candidates: Vec<String> = vec![env("RMIDITOOL_LANG")];
    candidates.extend(env("LANGUAGE").split(':').map(str::to_string));
    candidates.extend(["LC_ALL", "LC_MESSAGES", "LANG"].map(env));

    let locale = candidates
        .iter()
        // "fr_FR.UTF-8" -> "fr"
        .filter_map(|c| c.split(['_', '.', '@', '-']).next())
        .find(|code| available.iter().any(|l| l == code))
        .unwrap_or("en")
        .to_string();
    rust_i18n::set_locale(&locale);
}

/// "1 event" / "2 events". French uses the singular for 0 and 1.
pub fn events_count(count: usize) -> String {
    let singular = if rust_i18n::locale().starts_with("fr") {
        count <= 1
    } else {
        count == 1
    };
    if singular {
        t!("toolbar.events_one", count = count).to_string()
    } else {
        t!("toolbar.events_other", count = count).to_string()
    }
}
