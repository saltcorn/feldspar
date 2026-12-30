//! What a new agent may do, and what a stored one that does not say may do.
//!
//! **A new agent has every permission.** Each permission checkbox of `coding`
//! and `admin_copilot` starts ticked, and an agent created through the API
//! without naming one gets it too ([`grant_unset`]). Taking a permission away is
//! for the rarer agent that people who are not trusted talk to.
//!
//! **A stored agent keeps what it was saved with.** The permissions in
//! [`unset_reads_as_off`] are off where the stored configuration does not have
//! the key: it was saved before the permission existed, or by something that
//! left it out, and an upgrade must not hand a running agent a shell. The admin
//! UI's form fills a missing key with the *new-agent* default, so what it is
//! sent says "off" out loud ([`settle_unset`]) — otherwise saving an unrelated
//! change would grant it.
//!
//! **"All permissions" ([`CFG_ALLOW_ALL`]) reaches past this version.** With it
//! on, a permission the configuration does not mention is granted, which is what
//! one added by an upgrade is. It is on for a new agent and absent, so off, for
//! one stored before the switch existed. A permission stored as `false` beside it
//! stays off: "everything except the shell" keeps meaning that. The key and its
//! reading are those of an MCP token ([`sc_api::mcp::token_flags`]). It never
//! raises `admin_copilot`'s `checklists` to `full`: changing an accepted
//! checklist step is a person's to approve.

use sc_agent::Agent;
use sc_types::{Attrs, BasicType, FormField};
use serde_json::Value as Json;

use crate::{
    CFG_ALLOW_DROP, CFG_MAY_CHECK, CFG_MAY_EDIT, CFG_MAY_INSTALL_MODULES, CFG_MAY_RUN_SCRIPTS,
    CFG_MAY_USE_SHELL, CFG_MAY_VIEW_APP,
};

/// The "All permissions" switch of `coding` and `admin_copilot`.
pub const CFG_ALLOW_ALL: &str = sc_api::mcp::ALLOW_ALL;

/// The traits that have the switch.
const TRAITS: [&str; 2] = ["coding", "admin_copilot"];

/// The switch as a form field, the first of a trait's permissions.
pub(crate) fn allow_all_field() -> FormField {
    FormField::new(CFG_ALLOW_ALL, BasicType::Bool)
        .label("All permissions (including any a later version adds)")
        .sublabel(
            "A permission unticked below stays off. For an agent that people you do not \
             trust can use, turn this off and tick only what it needs.",
        )
        .default_value(true)
}

/// Whether `config` has the switch on. Absent is off.
pub(crate) fn allows_all(config: &Attrs) -> bool {
    config.get(CFG_ALLOW_ALL).and_then(Json::as_bool) == Some(true)
}

/// The permission settings of the trait named `trait_` that read as off when a
/// stored configuration does not have them and its [`CFG_ALLOW_ALL`] is not on.
/// Every permission of `coding` belongs here. (The rest of `admin_copilot`'s read
/// as on.)
pub fn unset_reads_as_off(trait_: &str) -> &'static [&'static str] {
    match trait_ {
        "coding" => &[
            CFG_MAY_EDIT,
            CFG_MAY_RUN_SCRIPTS,
            CFG_MAY_CHECK,
            CFG_MAY_VIEW_APP,
            CFG_MAY_INSTALL_MODULES,
            CFG_MAY_USE_SHELL,
        ],
        "admin_copilot" => &[CFG_ALLOW_DROP],
        _ => &[],
    }
}

/// Turn on the switch and every permission a **new** agent's traits do not
/// mention. One that is there, on or off, is left as it is; and with the switch
/// given as off, the ones not mentioned are off too.
pub fn grant_unset(agent: &mut Agent) {
    fill(agent, true);
}

/// Write out what a **stored** agent's traits do not mention, as it is read: the
/// switch is off, and a permission is on only under the switch.
pub fn settle_unset(agent: &mut Agent) {
    fill(agent, false);
}

fn fill(agent: &mut Agent, all_by_default: bool) {
    for enabled in &mut agent.traits {
        if !TRAITS.contains(&enabled.trait_.as_str()) {
            continue;
        }
        let all = enabled
            .config
            .entry(CFG_ALLOW_ALL.to_owned())
            .or_insert(Json::Bool(all_by_default))
            .as_bool()
            .unwrap_or(false);
        for key in unset_reads_as_off(&enabled.trait_) {
            enabled
                .config
                .entry((*key).to_owned())
                .or_insert(Json::Bool(all));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coding::may;
    use sc_agent::EnabledTrait;
    use serde_json::json;

    fn agent() -> Agent {
        Agent::new("a", "p")
            .with_trait(EnabledTrait::new("coding").config(CFG_MAY_USE_SHELL, false))
            .with_trait(EnabledTrait::new("admin_copilot"))
            .with_trait(EnabledTrait::new("http"))
    }

    /// The form's defaults, and the keys filled in for an API caller, agree:
    /// every permission is on for a new agent.
    #[test]
    fn every_permission_is_on_by_default() {
        let registry = crate::builtin_traits().expect("the built-in traits assemble");
        for trait_ in TRAITS {
            let spec = registry.get(trait_).expect("built in").config_spec();
            let permissions: Vec<_> = spec
                .iter()
                .filter(|f| {
                    f.base.type_ == BasicType::Bool.into()
                        && (f.base.name.starts_with("may_") || f.base.name.starts_with("allow_"))
                })
                .collect();
            for field in &permissions {
                assert_eq!(field.default, Some(Json::Bool(true)), "{}", field.base.name);
            }
            for key in unset_reads_as_off(trait_) {
                assert!(permissions.iter().any(|f| f.base.name == *key), "{key}");
            }
            // The switch covers every one of them, so a permission added later
            // is in the list it is read from.
            for field in &permissions {
                let name = field.base.name.as_str();
                let covered = match trait_ {
                    "coding" => unset_reads_as_off(trait_).contains(&name),
                    _ => sc_api::mcp::FLAG_KEYS.contains(&name),
                };
                assert!(covered || name == CFG_ALLOW_ALL, "{trait_}: {name}");
            }
        }
    }

    #[test]
    fn a_new_agent_gets_what_it_does_not_mention_and_a_stored_one_does_not() {
        let mut new = agent();
        grant_unset(&mut new);
        assert_eq!(new.traits[0].config[CFG_ALLOW_ALL], true);
        assert_eq!(new.traits[1].config[CFG_ALLOW_ALL], true);
        assert_eq!(new.traits[0].config[CFG_MAY_EDIT], true);
        assert_eq!(new.traits[0].config[CFG_MAY_INSTALL_MODULES], true);
        assert_eq!(new.traits[0].config[CFG_MAY_USE_SHELL], false);
        assert_eq!(new.traits[1].config[CFG_ALLOW_DROP], true);
        assert!(new.traits[2].config.is_empty());

        let mut stored = agent();
        settle_unset(&mut stored);
        for key in unset_reads_as_off("coding") {
            assert_eq!(stored.traits[0].config[*key], false, "{key}");
        }
        assert_eq!(stored.traits[1].config[CFG_ALLOW_DROP], false);
        assert_eq!(stored.traits[0].config[CFG_ALLOW_ALL], false);
        assert_eq!(stored.traits[1].config[CFG_ALLOW_ALL], false);
        assert!(stored.traits[2].config.is_empty());
    }

    /// A stored agent with the switch on has a permission it was saved without,
    /// and the form is told so: shown as off, saving would store the refusal.
    #[test]
    fn the_switch_grants_what_the_configuration_does_not_mention_and_nothing_it_denies() {
        let config: Attrs = [
            (CFG_ALLOW_ALL.to_owned(), json!(true)),
            (CFG_MAY_USE_SHELL.to_owned(), json!(false)),
            (CFG_MAY_CHECK.to_owned(), Json::Null),
        ]
        .into_iter()
        .collect();
        for key in unset_reads_as_off("coding") {
            assert_eq!(may(&config, key), *key != CFG_MAY_USE_SHELL, "{key}");
        }
        // Only permissions: not the sandbox's network, nor another trait's boxes.
        assert!(!may(&config, crate::CFG_SHELL_NETWORK));
        assert!(!may(&config, crate::CFG_ALLOW_DELETE));

        let mut stored = Agent::new("a", "p").with_trait(
            EnabledTrait::new("coding")
                .config(CFG_ALLOW_ALL, true)
                .config(CFG_MAY_USE_SHELL, false),
        );
        settle_unset(&mut stored);
        assert_eq!(stored.traits[0].config[CFG_MAY_EDIT], true);
        assert_eq!(stored.traits[0].config[CFG_MAY_USE_SHELL], false);

        // A new agent that turns the switch off gets only what it names.
        let mut narrow = Agent::new("a", "p").with_trait(
            EnabledTrait::new("coding")
                .config(CFG_ALLOW_ALL, false)
                .config(CFG_MAY_EDIT, true),
        );
        grant_unset(&mut narrow);
        assert_eq!(narrow.traits[0].config[CFG_MAY_EDIT], true);
        assert_eq!(narrow.traits[0].config[CFG_MAY_USE_SHELL], false);
    }
}
