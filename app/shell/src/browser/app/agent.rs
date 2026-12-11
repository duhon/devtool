//! The console tools of the Agent: the Kernel hands the Shell the tool calls of the Agent
//! turns a module started; the Shell answers them from the console, holds the run waiting
//! for approval and hands what the Agent's runs end with back to the turn.

use super::*;

/// An Agent console tool call: `session` is the tag of the turn it came in.
#[derive(Clone)]
pub(super) struct WorkspaceRequest {
    pub session: String,
    pub tool: String,
    pub arguments: Value,
    pub reply: Callback<Value>,
}

/// A console run the Agent waits to have approved.
#[derive(Clone, PartialEq)]
pub(super) struct Approval {
    pub service: String,
    pub title: String,
    pub request: String,
    pub endpoint: String,
}

/// How long the Agent's discovery may take before it is stopped.
const DISCOVERY_TIMEOUT_MS: i32 = 30_000;
/// How soon the Agent may discover the same connection (service and `#target`) again.
const DISCOVERY_COOLDOWN_MS: f64 = 60_000.0;
/// How many discoveries one Agent turn may start.
const DISCOVERIES_PER_TURN: u32 = 3;

/// A discovery the Agent started and waits for.
pub(super) struct AgentDiscovery {
    serial: u64,
    request: WorkspaceRequest,
    service: String,
    check_id: String,
    owner: CheckOwner,
}

/// The limits of the Agent's discovery: when each connection was last discovered and how
/// many discoveries each turn started.
#[derive(Default)]
pub(super) struct DiscoveryLimits {
    discovered: BTreeMap<(String, String), f64>,
    turns: BTreeMap<String, u32>,
}

impl App {
    /// A console tool call of the Agent turn `turn`.
    pub(super) fn agent_tool_call(
        &mut self,
        ctx: &Context<Self>,
        turn: String,
        call: String,
        tool: String,
        arguments: Value,
    ) {
        let session = turn.clone();
        let reply = ctx
            .link()
            .callback(move |result| Msg::AgentToolResult(session.clone(), call.clone(), result));
        let request = WorkspaceRequest {
            session: turn.clone(),
            tool,
            arguments,
            reply,
        };
        if let Err(error) = self.agent_tool(ctx, &request) {
            request.reply.emit(json!({ "error": error }));
        } else if request.tool == "console_run_check" {
            let approval = self.agent_approval(&turn);
            self.kernel.agent_approval(&turn, approval);
        }
    }

    /// The pending approval and edit of the turn `tag` end with `error`.
    pub(super) fn agent_revoke(&mut self, tag: &str, error: &str) {
        self.discovery_limits.turns.remove(tag);
        if let Some(pending) = self
            .agent_discovery
            .take_if(|pending| pending.request.session == tag)
        {
            self.stop_discovery(&pending.service);
            pending
                .request
                .reply
                .emit(json!({"error":"Agent turn ended; discovery stopped"}));
        }
        if self
            .agent_run
            .as_ref()
            .is_some_and(|run| run.request.session == tag)
        {
            let pending = self.agent_run.take().unwrap();
            pending.request.reply.emit(json!({ "error": error }));
        }
        if self
            .agent_edit
            .as_ref()
            .is_some_and(|edit| edit.request.session == tag)
        {
            let pending = self.agent_edit.take().unwrap();
            pending
                .request
                .reply
                .emit(json!({"error":"Agent turn ended before edit acknowledgement"}));
        }
    }

    /// The console run waiting for approval in the turn `tag`, as its module shows it.
    pub(super) fn agent_approval(&self, tag: &str) -> Option<Value> {
        self.agent_run
            .as_ref()
            .filter(|run| run.request.session == tag && !run.started)
            .map(|run| {
                json!({"service":run.approval.service,"title":run.approval.title,
                    "request":run.approval.request,"endpoint":run.approval.endpoint})
            })
    }

    /// The approved Agent run `key` ended: the Agent hears how.
    pub(super) fn agent_run_ended(&mut self, key: &str) {
        let Some(run) = self.runs.get(key).filter(|run| !run.view.running) else {
            return;
        };
        if !self
            .agent_run
            .as_ref()
            .is_some_and(|pending| pending.started && pending.operation == key)
        {
            return;
        }
        let pending = self.agent_run.take().expect("checked");
        let view = &run.view;
        pending.request.reply.emit(if view.result["cancelled"] == true {
            json!({"error":"Request cancelled by the user","cancelled":true,"status":view.status})
        } else if view.result.get("error").is_some() {
            json!({"error":error_text(&view.result),"status":view.status,
                "details":"Read console_read_debug for this check's full Debug"})
        } else {
            json!({"complete":true,"service":view.service,"checkId":pending.check_id,"status":view.status})
        });
    }

    /// The Agent asks to discover the check `checkId`. Discovery runs without approval but
    /// within limits: one at a time, at most [`DISCOVERIES_PER_TURN`] per turn, once a minute
    /// per connection, stopped after [`DISCOVERY_TIMEOUT_MS`].
    pub(super) fn agent_discover(
        &mut self,
        ctx: &Context<Self>,
        request: &WorkspaceRequest,
        service: &str,
    ) -> Result<(), String> {
        use services_kernel::agent::{page, string};
        if self.agent_discovery.is_some() {
            return Err("Another discovery is running; wait for its result".into());
        }
        let args = &request.arguments;
        let check_id = string(args, "checkId")?.to_owned();
        let line = self.agent_workspace.check_line(service, &check_id)?;
        if !services_kernel::modules::registry::loaded(service) {
            return Err(services_kernel::modules::registry::unavailable(service));
        }
        let check = self.check_at(service, line).ok_or("Check is unavailable")?;
        let connection = (
            service.to_owned(),
            check.text_of("target").trim().to_owned(),
        );
        let now = js_sys::Date::now();
        self.discovery_limits
            .discovered
            .retain(|_, at| now - *at < DISCOVERY_COOLDOWN_MS);
        if let Some(&at) = self.discovery_limits.discovered.get(&connection) {
            let ago = ((now - at) / 1000.0).floor();
            let wait = ((DISCOVERY_COOLDOWN_MS - (now - at)) / 1000.0).ceil();
            let schema = self.module_schema_at(service, line).ok_or_else(|| {
                format!("This connection was discovered {ago} s ago without a schema; read console_read_debug for this check, or discover again in {wait} s")
            })?;
            let offset = args["offset"].as_u64().unwrap_or(0) as usize;
            let limit = args["limit"].as_u64().unwrap_or(4000) as usize;
            request.reply.emit(json!({
                "service":service,"checkId":check_id,"cached":true,
                "note":format!("This connection was discovered {ago} s ago; this is its schema. It may be discovered again in {wait} s."),
                "schema":page(&schema.to_string(), offset, limit)
            }));
            return Ok(());
        }
        let limits = &mut self.discovery_limits;
        let count = limits.turns.entry(request.session.clone()).or_default();
        if *count >= DISCOVERIES_PER_TURN {
            return Err(format!(
                "Discovery limit reached: {DISCOVERIES_PER_TURN} per Agent turn. Read what was discovered with console_schema"
            ));
        }
        *count += 1;
        limits.discovered.insert(connection, now);
        self.agent_serial += 1;
        let serial = self.agent_serial;
        self.agent_discovery = Some(AgentDiscovery {
            serial,
            request: request.clone(),
            service: service.to_owned(),
            check_id,
            owner: CheckOwner {
                line: Some(line),
                anchor: self.anchor(service, line),
            },
        });
        let link = ctx.link().clone();
        let due = Closure::once_into_js(move || {
            link.send_message(Msg::AgentDiscoveryTimeout(serial));
        });
        if let Err(error) = window().set_timeout_with_callback_and_timeout_and_arguments_0(
            due.unchecked_ref(),
            DISCOVERY_TIMEOUT_MS,
        ) {
            self.agent_discovery = None;
            return Err(format!("Discovery timer failed: {error:?}"));
        }
        if !self.discover_check(service, Some(line)) {
            self.agent_discovery = None;
            return Err("Discovery did not start; read console_read_debug for this check".into());
        }
        Ok(())
    }

    /// The module of `service` shows a status that is not busy: the Agent's discovery of it
    /// ended with `text`.
    pub(super) fn agent_discovery_ended(&mut self, service: &str, text: &str, indicator: &str) {
        let Some(pending) = self
            .agent_discovery
            .take_if(|pending| pending.service == service)
        else {
            return;
        };
        let args = &pending.request.arguments;
        let offset = args["offset"].as_u64().unwrap_or(0) as usize;
        let limit = args["limit"].as_u64().unwrap_or(4000) as usize;
        let editor = self.console_editor(service);
        let schema = pending
            .owner
            .check_line(&editor)
            .and_then(|line| self.module_schema_at(service, line));
        pending.request.reply.emit(match schema {
            Some(schema) if indicator != "error" && indicator != "warning" => json!({
                "complete":true,"service":service,"checkId":pending.check_id,"status":text,
                "schema":services_kernel::agent::page(&schema.to_string(), offset, limit)
            }),
            _ => json!({"error":text,"status":text,
                "details":"Read console_read_debug for this check's discovery Debug"}),
        });
    }

    /// The Agent's discovery `serial` ran out of time: it is stopped.
    pub(super) fn agent_discovery_timeout(&mut self, serial: u64) {
        let Some(pending) = self
            .agent_discovery
            .take_if(|pending| pending.serial == serial)
        else {
            return;
        };
        self.stop_discovery(&pending.service);
        pending.request.reply.emit(json!({"error":format!(
            "Discovery took longer than {} s and was stopped",
            DISCOVERY_TIMEOUT_MS / 1000
        )}));
    }

    /// Stops the driver call of the module of `service` its status shows.
    fn stop_discovery(&mut self, service: &str) {
        if let Some(id) = self
            .module_status
            .get(service)
            .and_then(|status| status.request)
        {
            self.kernel.stop_request(id);
        }
    }
}
