//! A module's agent skills as **agent traits** (`sc_module::agent_skills`).
//!
//! `sc-module` is below `sc-agent`, so it says what a skill is and how to call
//! one, and this is where a skill becomes an [`AgentTrait`] — the one place
//! that sees both. Every module change rebuilds the set and installs it into
//! the agent services ([`AgentServices::install_module_traits`]), beside the
//! built-in traits: an agent given `run_bash` validates once the bash module is
//! installed, and says "unknown agent trait" again once it is removed.
//!
//! # Who may use an unsafe module's tools
//!
//! A skill of a module that declares itself unsafe can run programs on the
//! server — the bundled bash module's `run_bash` runs whatever the model
//! writes, as the server's operating-system user, or over SSH from it. That is
//! the coding trait's shell by another name, so it is offered on the shell's
//! terms: only to a run whose caller is an administrator **at the admin
//! console** ([`RunCaller::console_admin`]), never to a chat through an
//! application's exposed agent or a run a trigger computed the prompt of, and
//! only in `act` mode. Elsewhere the trait contributes no tools and no prompt,
//! and a call is refused saying why.
//!
//! # Beyond v1: admins only, read-only modes, the tables and the session header
//!
//! A skill may say `static admin_only = true`, and a tool `admin_only: true`:
//! such a tool is offered only to an administrator at the console, like an
//! unsafe module's, but in every mode. A tool that says `mutates: true` is
//! offered only to a run that acts, never to one that plans or explores. A
//! tool's `process` gets `db`, the tables as the run's caller: it reads and
//! writes what the caller's role may, and never with anyone else's authority
//! (a [`TableHost`] for the caller's principal, `viewer_only`, as a route's).
//! A skill with a `sessionHeader()` adds to the start of every session
//! (TODO-app-constructor AC12.1).
//!
//! # Which run
//!
//! A tool's `process` and `sessionHeader` get `run`, `{ id, context }`.
//! `context` is what the skill's own module passed as `skill_context` when it
//! started the run (`agents.start`), so a skill finds the record the run works
//! on from the run, not from the agent: one agent can work for many records.
//! It is `null` for a run the module did not start, such as a chat.
//!
//! [`AgentServices::install_module_traits`]: crate::agents::AgentServices::install_module_traits

use std::sync::Arc;

use sc_agent::{
    AgentTrait, RunCaller, RunId, RunMode, SessionContext, ToolsContext, TraitCheck, TraitContext,
};
use sc_api::code_host::{TableHost, TriggerRunHost, schema_snapshot};
use sc_catalog::{Catalog, ConsoleAdmin};
use sc_error::{Error, Result};
use sc_expr::{CodeHosts, JsEvaluator, TriggerHost};
use sc_llm::ToolSpec;
use sc_module::{CallHosts, ModuleAgentSkill, SkillCaller, SkillDescription, SkillTool};
use sc_types::{Attrs, FormField};
use serde_json::{Value as Json, json};

use crate::module_agents::skill_context;

/// One module's agent skill, as an agent trait.
pub struct ModuleAgentTrait {
    skill: Arc<ModuleAgentSkill>,
}

impl ModuleAgentTrait {
    /// The trait `skill` is.
    pub fn new(skill: Arc<ModuleAgentSkill>) -> ModuleAgentTrait {
        ModuleAgentTrait { skill }
    }

    /// Whether this run may be offered the skill at all: always, unless its
    /// module is unsafe — then only an administrator's run at the console, in
    /// `act` mode — or the skill is `admin_only`, then only an administrator's
    /// run at the console. `None` is no run in particular (validation, the
    /// admin UI), which sees the tools as configured.
    fn offered(&self, caller: Option<&RunCaller>, mode: RunMode) -> bool {
        let Some(caller) = caller else {
            return true;
        };
        let at_console = caller.console_admin().is_some();
        if self.skill.is_unsafe() && !(at_console && mode == RunMode::Act) {
            return false;
        }
        !self.skill.is_admin_only() || at_console
    }

    fn described(&self, cx: &ToolsContext<'_>, config: &Attrs) -> Option<SkillDescription> {
        self.offered(cx.caller, cx.mode)
            .then(|| self.skill.described(config))
    }

    /// The hosts a call into the skill is served from: the tables as `caller`,
    /// with only the caller's authority (reads and writes their role allows),
    /// and the triggers they may set off, as a route's call.
    async fn with_caller_hosts<T>(
        &self,
        catalog: &Catalog,
        caller: &RunCaller,
        triggers: Option<&Arc<sc_action::TriggerDispatcher>>,
        evaluator: Option<&Arc<dyn JsEvaluator>>,
        call: impl AsyncFnOnce(CallHosts<'_>) -> Result<T>,
    ) -> Result<T> {
        let principal = caller.principal();
        let table = TableHost::new(catalog)
            .for_caller(&principal)
            .viewer_only()
            .with_evaluator(evaluator.cloned());
        let trigger_host = triggers.map(|d| {
            TriggerRunHost::new(d, catalog)
                .caused_by(principal.role(), principal.user().cloned())
                .sharing(table.run_transaction())
        });
        let schema = schema_snapshot(catalog).ok();
        let hosts = CallHosts {
            hosts: CodeHosts {
                host: Some(&table),
                triggers: trigger_host.as_ref().map(|t| t as &dyn TriggerHost),
                ..CodeHosts::default()
            },
            schema: schema.as_deref(),
            ..CallHosts::default()
        };
        call(hosts).await
    }
}

/// Whether a run in `mode`, for `caller`, may have `tool`: one that changes
/// something only in `act` mode, and one marked `admin_only` only for an
/// administrator at the console. With no caller (the trait picker,
/// validation) every tool is listed.
fn tool_offered(tool: &SkillTool, caller: Option<&RunCaller>, mode: RunMode) -> bool {
    (!tool.mutates || mode == RunMode::Act)
        && (!tool.admin_only || caller.is_none_or(|c| c.console_admin().is_some()))
}

/// Who calls `skill`, in run `run`: with what the skill's own module started
/// the run with (`skill_context`), read from the run's attributes.
async fn skill_caller(
    catalog: &Catalog,
    caller: &RunCaller,
    run: RunId,
    skill: &ModuleAgentSkill,
) -> Result<SkillCaller> {
    let context = match sc_agent::load_run_attributes(catalog, run).await? {
        Some(attributes) => skill_context(&attributes, skill.module()),
        None => Json::Null,
    };
    Ok(SkillCaller {
        user: caller.user_ref().map(sc_auth::User::fields_json),
        admin: caller.console_admin().map(ConsoleAdmin::spawn_proof),
        run: json!({ "id": run.to_string(), "context": context }),
    })
}

/// Every agent skill the loaded modules supply, as traits.
pub fn module_agent_traits(skills: Vec<Arc<ModuleAgentSkill>>) -> Vec<Arc<dyn AgentTrait>> {
    skills
        .into_iter()
        .map(|skill| Arc::new(ModuleAgentTrait::new(skill)) as Arc<dyn AgentTrait>)
        .collect()
}

#[async_trait::async_trait]
impl AgentTrait for ModuleAgentTrait {
    fn name(&self) -> &str {
        self.skill.name()
    }

    fn description(&self) -> &str {
        self.skill.description()
    }

    fn config_spec(&self) -> Vec<FormField> {
        self.skill.config_spec()
    }

    /// Ask the module what this configuration offers — which is also what
    /// [`tools`](AgentTrait::tools) and [`prompt`](AgentTrait::prompt) answer
    /// from afterwards. A skill that cannot describe itself for this
    /// configuration takes the agent out of the live set with the module's
    /// reason.
    async fn validate_config(&self, check: &TraitCheck<'_>) -> Result<()> {
        self.skill
            .describe(check.config)
            .await
            .map(drop)
            .map_err(|e| {
                Error::config(format!(
                    "the agent skill `{}` of the module {} could not say what it offers: {}",
                    self.skill.name(),
                    self.skill.module(),
                    sc_error::format_chain(&e)
                ))
            })
    }

    fn tools(&self, cx: &ToolsContext<'_>, config: &Attrs) -> Vec<ToolSpec> {
        self.described(cx, config)
            .map(|described| {
                described
                    .tools
                    .into_iter()
                    .filter(|tool| tool_offered(tool, cx.caller, cx.mode))
                    .map(|tool| ToolSpec::new(tool.name, tool.description, tool.parameters))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn prompt(&self, cx: &ToolsContext<'_>, config: &Attrs) -> Option<String> {
        self.described(cx, config)?.prompt
    }

    async fn call(
        &self,
        config: &Attrs,
        tool: &str,
        args: &Json,
        ctx: &mut TraitContext<'_>,
    ) -> Result<Json> {
        if !self.offered(Some(ctx.caller), ctx.mode) {
            return Err(if self.skill.is_unsafe() {
                Error::invalid(format!(
                    "agent `{}` may not use `{tool}` in this run: it comes from the module {}, \
                     which declares itself unsafe (it can run programs on the server), so it is \
                     only for an administrator's run at the admin console, in act mode",
                    ctx.agent,
                    self.skill.module()
                ))
            } else {
                Error::auth(format!(
                    "`{tool}` is for an administrator at the console, and this run is not one's"
                ))
            });
        }
        if let Some(declared) = self
            .skill
            .described(config)
            .tools
            .iter()
            .find(|t| t.name == tool)
        {
            if declared.admin_only && ctx.caller.console_admin().is_none() {
                return Err(Error::auth(format!(
                    "`{tool}` is for an administrator at the console, and this run is not one's"
                )));
            }
            if declared.mutates && ctx.mode != RunMode::Act {
                return Err(Error::invalid(format!(
                    "`{tool}` changes things, and this run is in {} mode, which only reads",
                    ctx.mode.as_str()
                )));
            }
        }
        let caller = skill_caller(ctx.catalog, ctx.caller, ctx.run, &self.skill).await?;
        let skill = &self.skill;
        self.with_caller_hosts(
            ctx.catalog,
            ctx.caller,
            ctx.triggers,
            ctx.evaluator,
            async |hosts| skill.call(config, tool, args, &caller, hosts).await,
        )
        .await
    }

    async fn session_header(
        &self,
        config: &Attrs,
        cx: &mut SessionContext<'_>,
    ) -> Result<Option<String>> {
        if !self.skill.has_session_header() || !self.offered(Some(cx.caller), cx.mode) {
            return Ok(None);
        }
        let caller = skill_caller(cx.catalog, cx.caller, cx.run, &self.skill).await?;
        let skill = &self.skill;
        self.with_caller_hosts(
            cx.catalog,
            cx.caller,
            cx.triggers,
            cx.evaluator,
            async |hosts| skill.session_header(config, &caller, hosts).await,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_module::{AgentSkillManifest, ModuleHost};
    use serde_json::json;

    fn module_trait(unsafe_module: bool) -> ModuleAgentTrait {
        skill_trait(unsafe_module, false)
    }

    fn skill_trait(unsafe_module: bool, admin_only: bool) -> ModuleAgentTrait {
        let manifest = AgentSkillManifest {
            name: "run_bash".into(),
            label: "Bash".into(),
            description: "Run Bash command".into(),
            config_fields: Vec::new(),
            tools: vec![json!({ "name": "run_bash", "description": "Run a bash command" })],
            prompt: Some("use run_bash".into()),
            admin_only,
            session_header: false,
        };
        ModuleAgentTrait::new(Arc::new(ModuleAgentSkill::new(
            "@feldspar/bash",
            manifest,
            unsafe_module,
            Arc::new(ModuleHost::new("/tmp/does-not-need-to-exist")),
        )))
    }

    fn user(role: sc_types::Role) -> sc_auth::User {
        sc_auth::User::new(uuid::Uuid::new_v4(), role)
    }

    #[test]
    fn an_unsafe_modules_tools_are_only_an_administrators_at_the_console_in_act_mode() {
        let bash = module_trait(true);
        assert_eq!(bash.name(), "run_bash");
        // Validation and the admin UI list it as configured.
        assert!(bash.offered(None, RunMode::Plan));
        // A system run an administrator set going carries the console's proof.
        assert!(bash.offered(Some(&RunCaller::system()), RunMode::Act));
        assert!(!bash.offered(Some(&RunCaller::system()), RunMode::Plan));
        // Nobody vouched for these being at the console.
        for caller in [
            RunCaller::user(user(sc_types::Role::ADMIN)),
            RunCaller::exposed(user(sc_types::Role::ADMIN)),
            RunCaller::triggered(),
            RunCaller::anonymous(),
        ] {
            assert!(!bash.offered(Some(&caller), RunMode::Act), "{caller:?}");
        }
    }

    #[test]
    fn an_admin_only_skill_is_an_administrators_at_the_console_in_every_mode() {
        let skill = skill_trait(false, true);
        assert!(skill.offered(None, RunMode::Plan));
        assert!(skill.offered(Some(&RunCaller::system()), RunMode::Plan));
        assert!(skill.offered(Some(&RunCaller::system()), RunMode::Act));
        for caller in [
            RunCaller::user(user(sc_types::Role::ADMIN)),
            RunCaller::exposed(user(sc_types::Role::ADMIN)),
            RunCaller::triggered(),
            RunCaller::anonymous(),
        ] {
            assert!(!skill.offered(Some(&caller), RunMode::Act), "{caller:?}");
        }
    }

    #[test]
    fn a_mutating_tool_is_a_run_that_acts_and_an_admin_only_one_an_administrators() {
        let tool = |mutates, admin_only| SkillTool {
            name: "t".into(),
            description: String::new(),
            parameters: json!({}),
            mutates,
            admin_only,
        };
        let console = RunCaller::system();
        let visitor = RunCaller::anonymous();
        assert!(tool_offered(
            &tool(false, false),
            Some(&visitor),
            RunMode::Plan
        ));
        assert!(!tool_offered(
            &tool(true, false),
            Some(&console),
            RunMode::Plan
        ));
        assert!(tool_offered(
            &tool(true, false),
            Some(&visitor),
            RunMode::Act
        ));
        assert!(!tool_offered(
            &tool(false, true),
            Some(&visitor),
            RunMode::Act
        ));
        assert!(tool_offered(
            &tool(false, true),
            Some(&console),
            RunMode::Explore
        ));
        // With no run in particular (the trait picker, validation), an act-mode
        // listing has every tool.
        assert!(tool_offered(&tool(true, true), None, RunMode::Act));
    }

    #[test]
    fn a_safe_modules_tools_are_everyones() {
        let skill = module_trait(false);
        assert!(skill.offered(Some(&RunCaller::anonymous()), RunMode::Explore));
        assert!(skill.description().contains("@feldspar/bash"));
    }
}
