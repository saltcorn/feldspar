//! What configuration keys exist, and what each one is.
//!
//! A key is declared as a [`FormField`] — the vocabulary every configurable
//! thing in the system already speaks (§6.2) — grouped into a
//! [`ConfigSection`] so the settings screen has something to put a heading on.
//! That declaration is the *only* place a key is defined: it gives
//! [`crate::store`] the type to check a write against, gives the admin UI the
//! control to render, and gives the reader its default. Adding a setting is
//! adding one entry here.
//!
//! Sections are ordered as the screen shows them, and the fields within a
//! section as the form lays them out.

use std::sync::OnceLock;

use sc_types::FormField;

/// One configuration key: its declaration, plus the sentence under the control.
///
/// The help text is not part of [`FormField`] because a *label* is what every
/// consumer of that vocabulary needs and a paragraph is what only a settings
/// screen has room for — a file store's backend picker does not want one.
#[derive(Debug, Clone)]
pub struct ConfigDef {
    /// The key's name, type, default, options and `secret` flag.
    pub field: FormField,
    /// A sentence shown under the control. Empty when the label says it all.
    pub help: &'static str,
    /// Whether the settings screen **holds an edit to this key until the admin
    /// presses its card's Apply button**, rather than saving it as soon as it
    /// changes (the screen's default).
    ///
    /// For a key that cannot be saved alone: one the server checks together
    /// with others (`custom` TLS needs a certificate *and* its key; an SMTP
    /// username needs a password), so saving each as it was typed would be
    /// refused half-way through a correct edit; or one whose save acts at once
    /// and should not act on every keystroke (the admin subdomain moves the
    /// admin UI).
    pub applied: bool,
}

impl ConfigDef {
    /// Declare a key with no help text.
    pub fn new(field: FormField) -> ConfigDef {
        ConfigDef {
            field,
            help: "",
            applied: false,
        }
    }

    /// Declare a key with the sentence that goes under its control.
    pub fn help(field: FormField, help: &'static str) -> ConfigDef {
        ConfigDef {
            field,
            help,
            applied: false,
        }
    }

    /// The same key, saved with its card's Apply button ([`ConfigDef::applied`]).
    pub fn applied(self) -> ConfigDef {
        ConfigDef {
            applied: true,
            ..self
        }
    }

    /// The key this definition declares.
    pub fn key(&self) -> &str {
        self.field.name()
    }
}

/// A group of keys shown together, with a heading and an explanation.
#[derive(Debug, Clone)]
pub struct ConfigSection {
    /// Stable identifier (`ssl`), used by the API and by tests.
    pub name: &'static str,
    /// The heading the screen shows.
    pub label: &'static str,
    /// A paragraph under the heading: what these settings do, and what taking
    /// effect requires.
    pub description: &'static str,
    /// Whether the section **travels with the installation's structure**: it is
    /// exported into source control and deployed onto other instances
    /// (APP_SYNC_PROPOSAL §3.4). Most sections are this instance's own — its
    /// TLS, its mail server, its sign-in rules — and are not; the languages the
    /// applications are translated into and the base map are.
    pub portable: bool,
    /// The keys in this section, in form order.
    pub fields: Vec<ConfigDef>,
}

/// What the Backup screen includes: the selection an admin made last time,
/// stored so a tuned selection survives the dialog being closed.
///
/// [`internal_defs`] rather than a section, because it is not a setting anybody
/// types into a form — the shape is the Backup tab's, and the tab is what edits
/// it.
pub const BACKUP_INCLUDE: &str = "backup_include";

/// The automated backups: a list of `{ id, destination, frequency,
/// retention_days }`, written by the Backup tab's Automated backups card.
///
/// Internal for the reason [`BACKUP_INCLUDE`] is — a list of records is not a
/// form control.
pub const BACKUP_SCHEDULES: &str = "backup_schedules";

/// What each automated backup last did: `{ <schedule id>: { last_attempt_at,
/// last_success_at, last_error, last_file } }`.
///
/// A key of its own rather than fields on [`BACKUP_SCHEDULES`], because the two
/// have different writers: the admin edits the schedules and only the backup
/// scheduler writes this, so neither can overwrite the other's change with a
/// stale copy (the arrangement a trigger's `last_run_at` has).
pub const BACKUP_SCHEDULE_STATUS: &str = "backup_schedule_status";

/// When the server started, most recent last: a list of RFC 3339 instants
/// from the last [`STARTUP_HISTORY_DAYS`] days, written at every boot. What a
/// module's route reads as v1's `EventLog` startups — how often the server
/// restarted (`@saltcorn/heartbeat-monitor`).
pub const STARTUP_HISTORY: &str = "startup_history";

/// How many days of [`STARTUP_HISTORY`] are kept.
pub const STARTUP_HISTORY_DAYS: i64 = 7;

/// Notices for the administrators, newest last: a JSON list of `{ id, title,
/// lines, created_at }` the server writes about something an administrator
/// should read once (the row-level-security upgrade report,
/// TODO-type-hardening H8.6), shown in the admin UI until dismissed.
pub const ADMIN_NOTICES: &str = "admin_notices";

/// Whether the row-level-security upgrade report (TODO-type-hardening H8.6) has
/// been made: it runs on the first start of a version that makes RLS a hard
/// boundary, and never again.
pub const RLS_BOUNDARY_REPORTED: &str = "rls_boundary_reported";

/// Which LLM provider is the installation's default, by id: the one a new
/// application's builder agent, a translation and an eval call when nothing
/// names a provider.
///
/// Internal, because the LLM providers screen is what sets it — a pick-list of
/// providers is not a text box on the settings form. Unset, or naming a provider
/// that is gone, the default is the provider the configuration file supplies,
/// else the first by name (`sc_llm::default_llm_provider`).
pub const DEFAULT_LLM_PROVIDER: &str = "default_llm_provider";

/// Whether the admin UI's first-run onboarding (the "How do you want to build?"
/// dialogs) has been finished or skipped. Unset until then, so the first admin
/// to sign in is shown it once, and nobody after it is.
pub const ONBOARDING_DONE: &str = "onboarding_done";

/// Every section, in screen order.
pub fn config_sections() -> &'static [ConfigSection] {
    static SECTIONS: OnceLock<Vec<ConfigSection>> = OnceLock::new();
    SECTIONS.get_or_init(|| {
        vec![
            crate::ssl::ssl_section(),
            crate::email::email_section(),
            crate::development::development_section(),
            crate::authentication::authentication_section(),
            crate::localisation::localisation_section(),
            crate::visitors::visitors_section(),
        ]
    })
}

/// The sections that travel with the installation's structure
/// ([`ConfigSection::portable`]): the portable sections of the settings screen,
/// then the Maps settings.
///
/// The Maps settings are edited on the Analytics UI's own page and so are not
/// a section of the settings screen ([`config_sections`] does not list them);
/// they are given one here, named `maps`, because a structure file needs a name
/// to put them under.
pub fn portable_sections() -> &'static [ConfigSection] {
    static SECTIONS: OnceLock<Vec<ConfigSection>> = OnceLock::new();
    SECTIONS.get_or_init(|| {
        config_sections()
            .iter()
            .filter(|section| section.portable)
            .cloned()
            .chain(std::iter::once(ConfigSection {
                name: crate::maps::MAPS_SECTION,
                label: "Maps",
                description: "The base map the Analytics UI draws its layers over",
                portable: true,
                fields: crate::maps::map_defs(),
            }))
            .collect()
    })
}

/// The sections the settings screen is not shown on this host: the TLS section
/// while the host pins `ssl_mode = "proxy"` ([`crate::ssl::proxy_pinned`]).
pub fn hidden_sections(catalog: &sc_catalog::Catalog) -> Vec<&'static str> {
    if crate::ssl::proxy_pinned(catalog) {
        vec![crate::ssl::SSL_SECTION]
    } else {
        Vec::new()
    }
}

/// Keys that are stored configuration but belong to **no settings form**.
///
/// A key has to be declared to be stored at all ([`crate::store`] refuses an
/// undeclared one, which is what gives every value a type to be checked
/// against), but not every stored value is a setting an admin edits in a
/// generic form: the Backup tab's include-selection is written by the screen
/// that owns it, in the shape that screen defines. Declaring those here keeps
/// the write checkable and keeps them out of [`config_spec`] — the spec the
/// settings form renders and validates against — so no form grows a control for
/// a value it cannot edit.
pub fn internal_defs() -> &'static [ConfigDef] {
    static DEFS: OnceLock<Vec<ConfigDef>> = OnceLock::new();
    DEFS.get_or_init(|| {
        vec![
            ConfigDef::new(
                // `Json`, because the value is a record of lists and flags rather
                // than a scalar — the one shape a `FormField` accepts wholesale.
                FormField::new(BACKUP_INCLUDE, sc_types::BasicType::Json)
                    .label("What a backup includes"),
            ),
            ConfigDef::new(
                FormField::new(BACKUP_SCHEDULES, sc_types::BasicType::Json)
                    .label("Automated backups"),
            ),
            ConfigDef::new(
                FormField::new(BACKUP_SCHEDULE_STATUS, sc_types::BasicType::Json)
                    .label("What each automated backup last did"),
            ),
            ConfigDef::new(
                FormField::new(STARTUP_HISTORY, sc_types::BasicType::Json)
                    .label("When the server started"),
            ),
            ConfigDef::new(
                FormField::new(DEFAULT_LLM_PROVIDER, sc_types::BasicType::Text)
                    .label("Default LLM provider"),
            ),
            ConfigDef::new(
                FormField::new(ADMIN_NOTICES, sc_types::BasicType::Json)
                    .label("Notices for the administrators"),
            ),
            // Written by `feldspar app disable` and its kin, and the admin
            // interface's undo (SM7.5).
            ConfigDef::new(
                FormField::new(crate::switches::APP_SWITCHES, sc_types::BasicType::Json)
                    .label("Applications and routes switched off"),
            ),
            ConfigDef::new(
                FormField::new(RLS_BOUNDARY_REPORTED, sc_types::BasicType::Bool)
                    .label("Row-level security upgrade report made"),
            ),
            ConfigDef::new(
                FormField::new(ONBOARDING_DONE, sc_types::BasicType::Bool)
                    .label("Onboarding finished"),
            ),
            // Written by the store whenever `log_sql` is turned on, so the
            // echo can switch itself off an hour later (SM0.2).
            ConfigDef::new(
                FormField::new(crate::development::LOG_SQL_SINCE, sc_types::BasicType::Int)
                    .label("When SQL logging was turned on"),
            ),
            ConfigDef::new(
                FormField::new(
                    crate::authentication::FIRST_USER_TOKEN,
                    sc_types::BasicType::Text,
                )
                .label("First user token")
                .secret(),
            ),
            // A list of provider records, each checked against
            // `oauth_provider_spec` when it is saved.
            ConfigDef::new(
                FormField::new(
                    crate::authentication::OAUTH_PROVIDERS,
                    sc_types::BasicType::Json,
                )
                .label("External identity providers"),
            ),
            // The tokens Settings → Email's Authorize granted.
            crate::email::oauth_tokens_def(),
            // The account emails' templates and senders, each checked by
            // `account_emails::checked` when it is saved.
            ConfigDef::new(
                FormField::new(
                    crate::account_emails::ACCOUNT_EMAILS,
                    sc_types::BasicType::Json,
                )
                .label("Account email templates"),
            ),
        ]
        .into_iter()
        // The base maps: the Analytics UI's Settings page edits them, not a tab.
        .chain(crate::maps::map_defs())
        // The admin UI's name and icon: Settings → System edits them, not a form.
        .chain(crate::branding::branding_defs())
        // Made on first use, never edited (SM1.2).
        .chain(std::iter::once(crate::security_events::pseudonym_key_def()))
        .collect()
    })
}

/// Every key of every **section**'s [`FormField`], flattened — the spec a whole
/// settings *form* payload is validated against.
///
/// Deliberately not [`internal_defs`]: those are not on the form, so they are
/// neither rendered nor read back by it.
pub fn config_spec() -> Vec<FormField> {
    config_sections()
        .iter()
        .flat_map(|section| section.fields.iter().map(|def| def.field.clone()))
        .collect()
}

/// The declaration for `key`, if there is one — from the sections or from
/// [`internal_defs`], since both are keys the table may hold.
pub fn definition(key: &str) -> Option<FormField> {
    all_defs()
        .find(|def| def.key() == key)
        .map(|def| def.field.clone())
}

/// Every declared key's name, sections first.
pub fn known_keys() -> Vec<&'static str> {
    all_defs()
        .map(|def| def.field.name())
        // The declarations are `'static` (behind a `OnceLock`), so the names are
        // too — which is what lets an error message list them without cloning.
        .collect()
}

/// Every declaration this server understands: the sections' fields, then the
/// keys no form shows.
fn all_defs() -> impl Iterator<Item = &'static ConfigDef> {
    config_sections()
        .iter()
        .flat_map(|section| section.fields.iter())
        .chain(internal_defs().iter())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_declared_once() {
        let keys = known_keys();
        let mut sorted = keys.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), keys.len(), "duplicate configuration key");
        assert_eq!(config_spec().len() + internal_defs().len(), keys.len());
    }

    /// What travels with the installation's structure (APP_SYNC_PROPOSAL §3.4):
    /// the languages and the base map, and none of this instance's own — its
    /// TLS, mail server, sign-in rules or development settings.
    #[test]
    fn only_localisation_and_maps_are_portable() {
        let portable: Vec<&str> = portable_sections().iter().map(|s| s.name).collect();
        assert_eq!(portable, ["localisation", MAPS_SECTION_NAME]);
        let instance: Vec<&str> = config_sections()
            .iter()
            .filter(|s| !s.portable)
            .map(|s| s.name)
            .collect();
        assert_eq!(
            instance,
            ["ssl", "email", "development", "authentication", "visitors"]
        );
        // The maps section carries exactly the Maps settings' keys, which stay
        // off the settings form.
        let maps = portable_sections().last().unwrap();
        let keys: Vec<&str> = maps.fields.iter().map(ConfigDef::key).collect();
        assert_eq!(
            keys,
            [crate::MAP_STYLE, crate::MAP_STYLE_DARK, crate::MAP_HOSTS]
        );
        assert!(!config_spec().iter().any(|f| f.name() == crate::MAP_STYLE));
    }

    const MAPS_SECTION_NAME: &str = crate::maps::MAPS_SECTION;

    /// The keys no form shows are storable — `definition` finds them, so a write
    /// is checked — but they are **not** in the form's spec, which is what keeps
    /// the settings screen from rendering a control for them.
    #[test]
    fn an_internal_key_is_declared_but_not_on_the_form() {
        assert!(definition(BACKUP_INCLUDE).is_some());
        assert!(known_keys().contains(&BACKUP_INCLUDE));
        assert!(!config_spec().iter().any(|f| f.name() == BACKUP_INCLUDE));
        for key in [
            BACKUP_SCHEDULES,
            BACKUP_SCHEDULE_STATUS,
            DEFAULT_LLM_PROVIDER,
            crate::authentication::OAUTH_PROVIDERS,
            crate::authentication::FIRST_USER_TOKEN,
        ] {
            assert!(known_keys().contains(&key));
            assert!(!config_spec().iter().any(|f| f.name() == key));
        }
        // Nothing prints the first user's token back.
        assert!(definition(crate::authentication::FIRST_USER_TOKEN).is_some_and(|f| f.secret));
    }

    #[test]
    fn a_key_is_found_by_name_and_a_typo_is_not() {
        assert!(definition(crate::ssl::SSL_MODE).is_some());
        assert!(definition("ssl-mode").is_none());
    }

    #[test]
    fn every_declared_key_has_a_label() {
        for section in config_sections() {
            assert!(!section.label.is_empty());
            for def in &section.fields {
                assert!(
                    !def.field.base.label.is_empty(),
                    "`{}` has no label",
                    def.key()
                );
            }
        }
    }
}
