//! The Settings panel, built into the App: the modules and the App itself with the sources
//! they come from (install, update, remove), the sources of modules and shared settings,
//! and the model new Agent chats get. Only this module may manage modules and the App.
//!
//! The App checks the sources (once per Host process unless forced); a check that finds
//! updates or failing sources puts them on the Settings status.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use services_contracts::{
    agent::{
        ACCESS_LEVELS, Access, Catalog, Confirm, FUSION_MODEL_ID, FUSION_MODEL_NAME,
        MAX_ACCESS_LEVEL, Model, Options, PageActions,
    },
    package::APPLICATION_ID,
};
use services_sdk::{Cmd, Event, Module, cmd, time, ui};
use std::collections::BTreeSet;

use services_sdk::Failure;

const MODULES: &str = "settings-tab-modules";
const SOURCES: &str = "settings-tab-sources";
const AGENT: &str = "settings-tab-agent";
const TABS: [&str; 3] = [MODULES, SOURCES, AGENT];
/// The kv key of the tab shown last.
const TAB: &str = "tab";
const CHECK: &str = "check";
const LIST: &str = "sources";
const MODELS: &str = "models";
const CHANGE: &str = "change";
const SYNC: &str = "sync";
const DIFF: &str = "diff";
const RESOLVE: &str = "resolve";
const OPEN: &str = "open";
const UPDATE: &str = "update";
const SAVE_OPTIONS: &str = "options";
const ACCESS: &str = "access";
const SAVE_ACCESS: &str = "access-save";
const MCP: &str = "mcp";
const SYSTEM: &str = "system";

#[derive(Serialize, Deserialize)]
pub enum Msg {
    Tab,
    Check,
    /// Shows or hides a detail of a module row: `(row key, detail)`.
    Detail(String, Detail),
    /// Asks to confirm removing a module: `(row key, module)`.
    Remove(String, String),
    Forget,
    RemoveCancel,
    RemoveConfirm,
    /// Updates every installed module that has a newer version, the App last.
    UpdateAll,
    /// Installs `(source, module, version)`; the App row updates the App.
    Install(String, String, String),
    Reload,
    /// Opens a folder source.
    OpenSource(String),
    /// Shows or hides what the check of a source found: its slug.
    Status(String),
    /// Opens or closes the form that edits a source's name and GitHub token.
    Edit(Option<usize>),
    EditField(EditField),
    EditSave,
    ClearToken,
    RemoveSource(Option<usize>),
    RemoveSourceConfirm,
    Adding(bool),
    Field(Field),
    Add,
    Apply(String),
    /// Syncs a shared source with Local, opening Diff for each conflict.
    Sync(String),
    /// Sends the sensitive Dictionary values the sync asked about (`true`) or does not.
    SendSensitive(bool),
    Model,
    Reasoning,
    /// The Agent access level chosen on the slider.
    Level,
    PageActions,
    WebData,
    ReadDirectories,
    Shell,
    Write,
    /// Turns an MCP server on or off: its name.
    Mcp(String),
    /// Turns a skill of the Copilot configuration on or off: its name.
    Skill(String),
    /// Turns a custom agent of the Copilot configuration on or off: its name.
    SubAgent(String),
    Instructions,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Detail {
    Description,
    Notes,
    NewNotes,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Field {
    Name,
    Kind,
    Repository,
    Branch,
    Path,
    Token,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum EditField {
    Name,
    Token,
}

/// A source being edited.
#[derive(Clone)]
struct Edit {
    index: usize,
    name: String,
    token: String,
}

/// A source being added.
#[derive(Clone, Default)]
struct Draft {
    name: String,
    /// `github` or `folder`.
    kind: String,
    repository: String,
    branch: String,
    path: String,
    token: String,
}

#[derive(Default)]
pub struct Settings {
    /// The light of each tab: the state of its last operation.
    lights: [&'static str; 3],
    /// The tab a forced check was asked on.
    check_tab: &'static str,
    offset: f64,
    tab: String,
    /// The last check of the sources; `Null` where the Host can't check (no native host).
    check: Option<Value>,
    checking: bool,
    /// The newest check asked for; older answers are dropped.
    generation: u64,
    /// The operation the next check result belongs to: `true` when the user asked.
    forced: bool,
    /// What the last automatic check reported, so a repeat stays quiet.
    notice: String,
    /// The last operation, for the status: `(text, indicator)`.
    status: Option<(String, &'static str)>,
    /// A module change or source operation runs: `(operation, module removed with data)`.
    busy: Option<(String, Option<String>)>,
    open: BTreeSet<(String, Detail)>,
    confirming: Option<(String, String)>,
    forget: bool,
    /// The App is being updated, or is installed and waits for the reload.
    updating: bool,
    installed: Option<String>,
    /// Update all runs.
    batch: Option<Batch>,
    /// What Update all did before it updated the App, for the App's status.
    batched: Option<(String, &'static str)>,
    sources: Vec<Value>,
    sources_loaded: bool,
    warning: Option<String>,
    editing: Option<Edit>,
    /// The sources whose check findings are shown.
    statuses: BTreeSet<String>,
    removing: Option<usize>,
    /// The conflicts of a sync still to resolve in Diff.
    resolving: Option<Resolving>,
    draft: Option<Draft>,
    catalog: Option<Catalog>,
    options: Options,
    loading_models: bool,
    access: Access,
    access_loaded: bool,
    /// The MCP servers Copilot has configured: `(name, kind)`; `None` until loaded.
    mcp: Option<Vec<(String, String)>>,
    /// The skills, custom agents and instructions Copilot has configured; `None` until loaded.
    system: Option<System>,
}

/// What the Copilot configuration offers besides MCP servers: `(name, description)` pairs.
#[derive(Default)]
struct System {
    skills: Vec<(String, String)>,
    agents: Vec<(String, String)>,
    instructions: bool,
}

/// Update all: the modules still to update `(source, module, version, name)`, then the App
/// `(source, version)`.
#[derive(Default)]
struct Batch {
    queue: Vec<(String, String, String, String)>,
    app: Option<(String, String)>,
    total: usize,
    current: String,
    updated: Vec<String>,
    failed: Vec<String>,
}

/// A sync whose conflicts are settled one by one in Diff.
struct Resolving {
    slug: String,
    name: String,
    /// The conflicts not opened yet: `{file, left, right}`.
    queue: Vec<Value>,
    /// The file being compared.
    file: String,
    /// A source changed while its conflict was resolved.
    stale: Vec<String>,
    /// The resolution of `file` sent last, to send again once confirmed.
    text: String,
    /// The sensitive Dictionary variables (`set.VAR`) the sync or the resolution (`true`)
    /// would send to GitHub, waiting for the user to confirm.
    sensitive: Option<(Vec<String>, bool)>,
}

/// The sensitive variables a sync reply asks to confirm (`{sensitive:[…]}`).
fn sensitive(value: &Value) -> Option<Vec<String>> {
    let keys: Vec<String> = value["sensitive"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    (!keys.is_empty()).then_some(keys)
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

/// Whether version `a` is newer than `b`; versions are dotted numbers.
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |version: &str| -> Vec<u64> {
        version
            .split(['.', '-', '+'])
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    };
    parts(a) > parts(b)
}

/// What a check found for the user: the sources that failed, and the settings and installed
/// modules that can be updated.
pub fn summary(check: &Value) -> (Vec<String>, Vec<String>) {
    let sources = check["sources"].as_array().cloned().unwrap_or_default();
    let mut errors = Vec::new();
    let mut updates = Vec::new();
    for source in &sources {
        let name = text(source, "name");
        if let Some(error) = source["error"].as_str() {
            errors.push(format!("{name}: {error}"));
        }
        let changed = source["changes"]
            .as_array()
            .is_some_and(|changes| !changes.is_empty());
        if source["skills"] == true && (source["applied"] != true || changed) {
            updates.push(format!("skills of {name}"));
        }
        if ["source", "both", "conflict"].contains(&source["sync"]["state"].as_str().unwrap_or(""))
        {
            updates.push(format!("settings of {name}"));
        }
    }
    for (id, installed) in check["installed"].as_object().into_iter().flatten() {
        let (Some(slug), Some(version)) =
            (installed["source"].as_str(), installed["version"].as_str())
        else {
            continue;
        };
        let newest = sources
            .iter()
            .filter(|source| source["slug"] == slug)
            .flat_map(|source| source["modules"].as_array().cloned().unwrap_or_default())
            .filter(|offer| offer["id"] == id.as_str() && offer.get("unsupported").is_none())
            .filter_map(|offer| offer["version"].as_str().map(str::to_owned))
            .find(|offered| newer(offered, version));
        if let Some(newest) = newest {
            updates.push(format!("{id} {newest}"));
        }
    }
    (errors, updates)
}

/// A module with one source: what the source offers and what is installed from it. A module
/// installed from no source, or from one that no longer offers it, has a row of its own.
struct Row<'a> {
    id: &'a str,
    slug: Option<&'a str>,
    source: Option<&'a Value>,
    /// The versions the source offers, newest first.
    offers: Vec<&'a Value>,
    installed: Option<&'a Value>,
}

impl Row<'_> {
    fn key(&self) -> String {
        format!("{}/{}", self.slug.unwrap_or_default(), self.id)
    }

    fn app(&self) -> bool {
        self.id == APPLICATION_ID
    }

    fn title(&self) -> &str {
        self.installed
            .and_then(|installed| installed["name"].as_str())
            .or_else(|| self.offers.first()?["name"].as_str())
            .unwrap_or(self.id)
    }

    fn description(&self) -> &str {
        self.offers
            .first()
            .and_then(|offer| offer["description"].as_str())
            .or_else(|| self.installed?["description"].as_str())
            .unwrap_or_default()
    }

    /// The newer version an installed module (or the App, running `app_version`) updates to.
    fn update(&self, app_version: Option<&str>) -> Option<&str> {
        let installed = self.installed?;
        self.slug?;
        let base = match self.app() {
            true => app_version,
            false => installed["version"].as_str(),
        };
        let offered = self.newest()?["version"].as_str()?;
        base.is_none_or(|base| newer(offered, base))
            .then_some(offered)
    }

    /// The newest version the source offers that can be installed here.
    fn newest(&self) -> Option<&Value> {
        self.offers
            .iter()
            .copied()
            .find(|offer| offer.get("unsupported").is_none())
    }
}

fn rows(check: &Value) -> Vec<Row<'_>> {
    let sources: Vec<&Value> = check["sources"].as_array().into_iter().flatten().collect();
    let mut rows: Vec<Row> = Vec::new();
    for source in &sources {
        let slug = source["slug"].as_str();
        for offer in source["modules"].as_array().into_iter().flatten() {
            let id = offer["id"].as_str().unwrap_or_default();
            match rows.iter_mut().find(|row| row.id == id && row.slug == slug) {
                Some(row) => row.offers.push(offer),
                None => rows.push(Row {
                    id,
                    slug,
                    source: Some(source),
                    offers: vec![offer],
                    installed: None,
                }),
            }
        }
    }
    for (id, installed) in check["installed"].as_object().into_iter().flatten() {
        let slug = installed["source"].as_str();
        match rows
            .iter_mut()
            .find(|row| slug.is_some() && row.id == id && row.slug == slug)
        {
            Some(row) => row.installed = Some(installed),
            None => rows.push(Row {
                id,
                slug,
                source: sources
                    .iter()
                    .copied()
                    .find(|source| slug.is_some() && source["slug"].as_str() == slug),
                offers: Vec::new(),
                installed: Some(installed),
            }),
        }
    }
    rows.sort_by(|a, b| (!a.app(), a.id).cmp(&(!b.app(), b.id)));
    rows
}

const TOKEN_HINT: &str = "For private repositories and higher GitHub limits. Without a token, the token of a signed-in GitHub CLI (gh auth token) is used.";

fn location(source: &Value) -> String {
    if source["kind"] == "github" {
        let mut out = text(source, "repository");
        if let Some(branch) = source["branch"].as_str() {
            out.push_str(&format!(" @ {branch}"));
        }
        if let Some(path) = source["path"].as_str() {
            out.push_str(&format!(" / {path}"));
        }
        out
    } else {
        text(source, "path")
    }
}

fn category(model: &Model) -> &str {
    match model.category.as_deref().unwrap_or("") {
        "lightweight" => "Lightweight",
        "versatile" => "Versatile",
        "powerful" => "Powerful",
        "automatic" => "Automatic",
        other => other,
    }
}

/// The status of an operation that finished: `{operation} · OK`, `· WARNING · …` or
/// `· ERROR · …`.
fn outcome(
    operation: &str,
    result: &Result<Value, services_sdk::Failure>,
) -> (String, &'static str) {
    match result {
        Ok(value) => match value["warning"].as_str() {
            Some(warning) => (format!("{operation} · WARNING · {warning}"), "warning"),
            None => (format!("{operation} · OK"), "ok"),
        },
        Err(failure) => (
            format!("{operation} · ERROR · {}", failure.message),
            "error",
        ),
    }
}

impl Settings {
    fn tab_name(&self) -> &'static str {
        TABS.into_iter()
            .find(|tab| *tab == self.tab)
            .unwrap_or(MODULES)
    }

    fn status(&self) -> Cmd {
        match &self.status {
            Some((text, indicator)) => cmd::status(text, indicator),
            None => cmd::status("", "idle"),
        }
    }

    /// Reports an operation on the status line and the light of the tab it belongs to.
    fn report(&mut self, tab: &'static str, text: String, indicator: &'static str) -> Cmd {
        if let Some(light) = TABS.iter().position(|known| *known == tab) {
            self.lights[light] = indicator;
        }
        self.status = Some((text, indicator));
        self.status()
    }

    fn running(&mut self, tab: &'static str, operation: &str) -> Cmd {
        self.report(tab, format!("{operation} · Running…"), "busy")
    }

    fn date(&self, seconds: &Value) -> String {
        time::date(seconds.as_f64().unwrap_or_default() * 1e3, self.offset)
    }

    fn check(&mut self, force: bool) -> Vec<Cmd> {
        self.generation += 1;
        self.checking = true;
        self.forced = force;
        if force {
            self.check_tab = self.tab_name();
        }
        let mut commands = vec![cmd::modules_check(
            format!("{CHECK}:{}", self.generation),
            force,
        )];
        if force {
            commands.push(self.running(self.check_tab, "Check sources"));
        }
        commands
    }

    fn checked(&mut self, result: Result<Value, services_sdk::Failure>) -> Vec<Cmd> {
        self.checking = false;
        let (text, indicator) = match result {
            Ok(Value::Null) => {
                self.check = Some(Value::Null);
                return Vec::new();
            }
            Ok(value) => {
                let (errors, updates) = summary(&value);
                self.check = Some(value);
                let mut status = match errors.is_empty() {
                    true => ("Check sources · OK".to_owned(), "ok"),
                    false => (
                        format!("Check sources · WARNING · {}", errors.join("; ")),
                        "warning",
                    ),
                };
                if !updates.is_empty() {
                    let updates = format!("Updates available: {}", updates.join(", "));
                    status.0 = match errors.is_empty() {
                        true => format!("Check sources · {updates}"),
                        false => format!("{} · {updates}", status.0),
                    };
                    if errors.is_empty() {
                        status.1 = "warning";
                    }
                }
                status
            }
            Err(failure) => (
                format!("Check sources · ERROR · {}", failure.message),
                "error",
            ),
        };
        // Automatic checks speak up only about something new.
        let notice = if text.ends_with(" · OK") {
            String::new()
        } else {
            text.clone()
        };
        let speak = self.forced || (!notice.is_empty() && notice != self.notice);
        self.notice = notice;
        if speak {
            // Automatic checks report source problems on Sources, updates on Modules.
            let tab = match (self.forced, indicator) {
                (true, _) => self.check_tab,
                (false, "warning" | "error") => SOURCES,
                (false, _) => MODULES,
            };
            vec![self.report(tab, text, indicator)]
        } else {
            Vec::new()
        }
    }

    /// Loads what the tab shown needs and has not loaded yet.
    fn load(&mut self) -> Vec<Cmd> {
        let mut commands = Vec::new();
        if self.tab == SOURCES && !self.sources_loaded && self.busy.is_none() {
            self.busy = Some(("Load sources".into(), None));
            commands.push(cmd::sources_list(LIST));
        }
        if self.tab == AGENT && self.catalog.is_none() && !self.loading_models {
            self.loading_models = true;
            commands.push(cmd::agent_models(MODELS));
            commands.push(self.running(AGENT, "Load Copilot models"));
        }
        if self.tab == AGENT && !self.access_loaded {
            self.access_loaded = true;
            commands.push(cmd::agent_access(ACCESS));
        }
        if self.tab == AGENT && self.access.level == 2 {
            if self.mcp.is_none() {
                commands.push(cmd::agent_mcp(MCP));
            }
            if self.system.is_none() {
                commands.push(cmd::agent_system(SYSTEM));
            }
        }
        commands
    }

    /// Saves the Agent access; a new chat turn reads it.
    fn save_access(&mut self, access: Access) -> Vec<Cmd> {
        if let Err(error) = access.validate() {
            return vec![self.report(AGENT, format!("Agent access · ERROR · {error}"), "error")];
        }
        let value = serde_json::to_value(&access).unwrap_or_default();
        self.access = access;
        let mut commands = vec![
            cmd::agent_access_save(SAVE_ACCESS, &value),
            self.running(AGENT, "Agent access"),
        ];
        commands.extend(self.load());
        commands
    }

    fn change(&mut self, operation: &str, command: Cmd, forgetting: Option<String>) -> Vec<Cmd> {
        self.busy = Some((operation.to_owned(), forgetting));
        vec![command, self.running(operation_tab(operation), operation)]
    }

    fn update_all(&mut self) -> Vec<Cmd> {
        if self.busy.is_some() || self.updating || self.batch.is_some() {
            return Vec::new();
        }
        let Some(check) = self.check.as_ref() else {
            return Vec::new();
        };
        let app_version = check["installed"][APPLICATION_ID]["version"].as_str();
        let mut batch = Batch::default();
        for row in rows(check) {
            let Some(version) = row.update(app_version) else {
                continue;
            };
            let slug = row.slug.unwrap_or_default().to_owned();
            match row.app() {
                true => batch.app = Some((slug, version.to_owned())),
                false => batch.queue.push((
                    slug,
                    row.id.to_owned(),
                    version.to_owned(),
                    row.title().to_owned(),
                )),
            }
        }
        batch.total = batch.queue.len();
        if batch.total == 0 && batch.app.is_none() {
            return Vec::new();
        }
        self.batch = Some(batch);
        self.next_update()
    }

    /// Update all installs its next module; after the last one, the App or a new check.
    fn next_update(&mut self) -> Vec<Cmd> {
        let Some(batch) = self.batch.as_mut() else {
            return Vec::new();
        };
        if !batch.queue.is_empty() {
            let (source, id, version, name) = batch.queue.remove(0);
            let text = format!(
                "Update all · Running… {}/{} {name}",
                batch.total - batch.queue.len(),
                batch.total
            );
            batch.current = name;
            self.busy = Some(("Install module".into(), None));
            return vec![
                cmd::modules_install(CHANGE, &source, &id, &version),
                self.report(MODULES, text, "busy"),
            ];
        }
        let batch = self.batch.take().unwrap_or_default();
        let mut text = match batch.updated.is_empty() {
            true => "Update all".to_owned(),
            false => format!("Update all · Updated {}", batch.updated.join(", ")),
        };
        let indicator = match batch.failed.is_empty() {
            true => "ok",
            false => {
                text.push_str(&format!(" · ERROR · {}", batch.failed.join("; ")));
                "error"
            }
        };
        if let Some((source, version)) = batch.app {
            self.batched = (batch.total > 0).then_some((text, indicator));
            self.updating = true;
            self.installed = Some(source.clone());
            return vec![
                cmd::app_update(UPDATE, &source, &version),
                self.running(MODULES, "Install update"),
            ];
        }
        if indicator == "ok" {
            text = text.replacen("Update all", "Update all · OK", 1);
        }
        let mut commands = self.check(false);
        commands.push(self.report(MODULES, text, indicator));
        commands
    }

    /// Saves `list`; configured sources are sent with their slug so they keep their data.
    fn save(&mut self, operation: &str, list: Vec<Value>) -> Vec<Cmd> {
        let entries: Vec<Value> = list
            .into_iter()
            .map(|mut source| {
                if let Some(slug) = source.get("slug").cloned() {
                    source["id"] = slug;
                }
                source
            })
            .collect();
        self.change(operation, cmd::sources_save(CHANGE, &entries), None)
    }

    fn load_sources(&mut self, value: &Value) {
        self.sources = value["sources"].as_array().cloned().unwrap_or_default();
        self.warning = value["warning"].as_str().map(str::to_owned);
        self.sources_loaded = true;
    }

    /// A module change or source operation finished.
    fn changed(&mut self, result: Result<Value, services_sdk::Failure>) -> Vec<Cmd> {
        let Some((operation, _)) = self.busy.take() else {
            return Vec::new();
        };
        if operation == "Install module"
            && let Some(batch) = self.batch.as_mut()
        {
            match &result {
                Ok(value) => batch.updated.push(format!(
                    "{} {}",
                    text_of(&value["installed"], "name"),
                    text_of(&value["installed"], "version")
                )),
                Err(failure) => batch
                    .failed
                    .push(format!("{}: {}", batch.current, failure.message)),
            }
            return self.next_update();
        }
        let (mut text, indicator) = outcome(&operation, &result);
        let mut commands = Vec::new();
        if let Ok(value) = &result {
            match operation.as_str() {
                "Install module" => {
                    let module = &value["installed"];
                    let replaced = value["replaced"]
                        .as_str()
                        .map(|version| format!(" (was {version})"))
                        .unwrap_or_default();
                    text = format!(
                        "Installed {} {}{replaced}",
                        text_of(module, "name"),
                        text_of(module, "version")
                    );
                }
                "Remove module" => {
                    let removed = text_of(value, "removed");
                    text = if let Some(warning) = value["warning"].as_str() {
                        format!("Removed {removed} · WARNING · {warning}")
                    } else if value["forgotten"] == true {
                        format!("Removed {removed} and its data")
                    } else {
                        format!("Removed {removed}")
                    };
                }
                "Load sources" => {
                    self.load_sources(value);
                    return Vec::new();
                }
                _ => {
                    self.load_sources(value);
                    match operation.as_str() {
                        "Add source" => self.draft = None,
                        "Edit source" | "Clear GitHub token" => self.editing = None,
                        "Remove source" => self.removing = None,
                        _ => {}
                    }
                }
            }
            commands.extend(self.check(false));
        } else if operation == "Load sources" {
            self.sources_loaded = true;
        }
        commands.push(self.report(operation_tab(&operation), text, indicator));
        commands
    }

    /// Checks the sources again without announcing it.
    fn refresh(&mut self) -> Vec<Cmd> {
        self.generation += 1;
        self.checking = true;
        self.forced = false;
        vec![cmd::modules_check(
            format!("{CHECK}:{}", self.generation),
            true,
        )]
    }

    /// The sync applied what it could: the conflicts go to Diff one by one.
    fn synced(&mut self, result: Result<Value, Failure>) -> Vec<Cmd> {
        self.busy = None;
        let value = match result {
            Ok(value) => value,
            Err(failure) => {
                self.resolving = None;
                let (text, indicator) = outcome("Sync source", &Err(failure));
                return vec![self.report(SOURCES, text, indicator)];
            }
        };
        if let Some(keys) = sensitive(&value) {
            return self.ask_sensitive(keys, false);
        }
        let conflicts = value["conflicts"].as_array().cloned().unwrap_or_default();
        let errors: Vec<&str> = value["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if let Some(resolving) = &mut self.resolving {
            resolving.queue = conflicts;
            resolving.stale = errors.iter().map(|error| (*error).to_owned()).collect();
        }
        if self.resolving.as_ref().is_some_and(|r| !r.queue.is_empty()) {
            return self.next_conflict();
        }
        self.sync_done()
    }

    /// Opens the next conflict in Diff, Local on the left and the source on the right.
    fn next_conflict(&mut self) -> Vec<Cmd> {
        let Some(resolving) = &mut self.resolving else {
            return Vec::new();
        };
        let conflict = resolving.queue.remove(0);
        resolving.file = text(&conflict, "file");
        let language = if resolving.file.ends_with(".json") {
            "json"
        } else {
            ""
        };
        let open = cmd::diff_open(
            DIFF,
            conflict["left"].as_str().unwrap_or_default(),
            conflict["right"].as_str().unwrap_or_default(),
            &format!("Local · {}", resolving.file),
            &format!("{} · {}", resolving.name, resolving.file),
            language,
        );
        let status = format!("Sync source · Resolve {} in Diff", resolving.file);
        vec![open, self.report(SOURCES, status, "busy")]
    }

    /// Diff answered: Done writes the settled text to both sides; Stop leaves the conflicts.
    fn compared(&mut self, result: Result<Value, Failure>) -> Vec<Cmd> {
        let Some(resolving) = &self.resolving else {
            return Vec::new();
        };
        match result {
            Ok(value) => {
                let text = value["text"].as_str().unwrap_or_default().to_owned();
                let command =
                    cmd::sources_resolve(RESOLVE, &resolving.slug, &resolving.file, &text, false);
                if let Some(resolving) = &mut self.resolving {
                    resolving.text = text;
                }
                self.busy = Some(("Sync source".into(), None));
                vec![command]
            }
            Err(_) => {
                let name = resolving.name.clone();
                self.resolving = None;
                let mut commands = vec![self.report(
                    SOURCES,
                    format!("Sync source · Stopped · conflicts with {name} stay"),
                    "warning",
                )];
                commands.extend(self.refresh());
                commands
            }
        }
    }

    fn resolved(&mut self, result: Result<Value, Failure>) -> Vec<Cmd> {
        self.busy = None;
        let Some(resolving) = &mut self.resolving else {
            return Vec::new();
        };
        match result {
            Ok(value) if sensitive(&value).is_some() => {
                let keys = sensitive(&value).unwrap_or_default();
                return self.ask_sensitive(keys, true);
            }
            Ok(value) => {
                if value["written"] == false {
                    resolving.stale.push(format!(
                        "{} changed in {} meanwhile; check and sync again",
                        resolving.file, resolving.name
                    ));
                }
            }
            Err(failure) => resolving.stale.push(failure.message),
        }
        if resolving.queue.is_empty() {
            self.sync_done()
        } else {
            self.next_conflict()
        }
    }

    /// The sync would send new values of sensitive Dictionary variables: the user decides.
    fn ask_sensitive(&mut self, keys: Vec<String>, resolution: bool) -> Vec<Cmd> {
        let Some(resolving) = &mut self.resolving else {
            return Vec::new();
        };
        resolving.sensitive = Some((keys, resolution));
        vec![self.report(
            SOURCES,
            "Sync source · Confirm sending secrets".into(),
            "warning",
        )]
    }

    fn sync_done(&mut self) -> Vec<Cmd> {
        let problems = self
            .resolving
            .take()
            .map(|resolving| resolving.stale)
            .unwrap_or_default();
        let (text, indicator) = if problems.is_empty() {
            ("Sync source · OK".to_owned(), "ok")
        } else {
            (
                format!("Sync source · WARNING · {}", problems.join("; ")),
                "warning",
            )
        };
        let mut commands = vec![self.report(SOURCES, text, indicator)];
        commands.extend(self.refresh());
        commands
    }

    fn current(&self) -> Option<&Model> {
        let catalog = self.catalog.as_ref()?;
        let id = self
            .options
            .model
            .as_ref()
            .or(catalog.current.model.as_ref())?;
        catalog.models.iter().find(|model| &model.id == id)
    }

    fn efforts(&self) -> &[String] {
        self.current()
            .map(|model| model.reasoning_efforts.as_slice())
            .unwrap_or_default()
    }

    fn default_effort(&self) -> Option<&str> {
        self.catalog
            .as_ref()
            .filter(|_| self.options.model.is_none())
            .and_then(|catalog| catalog.current.reasoning_effort.as_deref())
            .or_else(|| {
                self.current()
                    .and_then(|model| model.default_reasoning_effort.as_deref())
            })
    }

    /// The saved level, otherwise the level new chats get by default.
    fn reasoning_level(&self) -> Option<usize> {
        let efforts = self.efforts();
        self.options
            .reasoning_effort
            .as_deref()
            .or(self.default_effort())
            .and_then(|effort| efforts.iter().position(|level| level == effort))
    }

    fn model_id(&self) -> String {
        self.options
            .model
            .clone()
            .or_else(|| self.catalog.as_ref()?.current.model.clone())
            .unwrap_or_else(|| FUSION_MODEL_ID.into())
    }

    fn choose(&mut self, options: Options) -> Vec<Cmd> {
        let result = self
            .catalog
            .as_ref()
            .ok_or_else(|| "Load Copilot models first".to_owned())
            .and_then(|catalog| options.validate(&catalog.models));
        match result {
            Ok(()) => {
                let value = serde_json::to_value(&options).unwrap_or_default();
                self.options = options;
                vec![
                    cmd::agent_options(SAVE_OPTIONS, Some(&value)),
                    self.running(AGENT, "New Agent chat settings"),
                ]
            }
            Err(error) => vec![self.report(
                AGENT,
                format!("New Agent chat settings · ERROR · {error}"),
                "error",
            )],
        }
    }

    fn reasoning(&mut self, level: usize) -> Vec<Cmd> {
        let Some(model) = self.current() else {
            return Vec::new();
        };
        let Some(effort) = model.reasoning_efforts.get(level).cloned() else {
            return Vec::new();
        };
        // Choosing the model's own default stores no level, so new chats keep following it.
        let options = Options {
            model: Some(model.id.clone()),
            reasoning_effort: (model.default_reasoning_effort.as_ref() != Some(&effort))
                .then_some(effort),
        };
        self.choose(options)
    }

    fn models_loaded(&mut self, result: Result<Value, services_sdk::Failure>) -> Vec<Cmd> {
        self.loading_models = false;
        let loaded = result.map_err(|failure| failure.message).and_then(|value| {
            let catalog = serde_json::from_value::<Catalog>(value["catalog"].clone())
                .map_err(|error| format!("Invalid Copilot model catalog: {error}"))?;
            if !catalog.models.iter().any(|model| model.enabled) {
                return Err("No Copilot chat models are available for this account".into());
            }
            let options = serde_json::from_value::<Options>(value["options"].clone())
                .map_err(|error| format!("Invalid Agent model settings: {error}"));
            self.catalog = Some(catalog);
            let options = options?;
            options.validate(&self.catalog.as_ref().expect("loaded").models)?;
            self.options = options;
            Ok(())
        });
        vec![match loaded {
            Ok(()) => self.report(AGENT, "Load Copilot models · OK".into(), "ok"),
            Err(error) => self.report(
                AGENT,
                format!("Load Copilot models · ERROR · {error}"),
                "error",
            ),
        }]
    }
}

/// The tab an operation belongs to.
fn operation_tab(operation: &str) -> &'static str {
    match operation {
        "Install module" | "Remove module" => MODULES,
        _ => SOURCES,
    }
}

fn text_of(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

impl Module for Settings {
    type Msg = Msg;

    fn update(&mut self, event: Event<Msg>) -> Vec<Cmd> {
        match event {
            Event::Init { settings } => {
                self.offset = settings["timezoneOffset"].as_f64().unwrap_or_default();
                self.tab = MODULES.into();
                let mut commands = vec![cmd::kv_get(TAB, TAB)];
                commands.extend(self.check(false));
                commands
            }
            Event::Shown => {
                let mut commands = Vec::new();
                // The Host checks once per process; later asks get its saved results.
                if !self.checking {
                    commands.extend(self.check(false));
                }
                commands.extend(self.load());
                commands
            }
            Event::Modules => {
                if self.checking {
                    Vec::new()
                } else {
                    self.check(false)
                }
            }
            Event::Reply { tag, result } => self.reply(&tag, result),
            Event::Ui { msg, value } => self.ui(msg, value.unwrap_or_default()),
            _ => Vec::new(),
        }
    }

    fn view(&self) -> Option<ui::Node> {
        let light = |tab: &str| {
            TABS.iter()
                .position(|known| *known == tab)
                .map_or("idle", |index| match self.lights[index] {
                    "" => "idle",
                    light => light,
                })
        };
        // Without the native host there are no modules and sources to manage.
        let native = !matches!(self.check, Some(Value::Null));
        let mut tabs = Vec::new();
        if native {
            tabs.push(ui::tab(MODULES, "Modules", self.view_modules()).indicator(light(MODULES)));
            tabs.push(ui::tab(SOURCES, "Sources", self.view_sources()).indicator(light(SOURCES)));
        }
        tabs.push(ui::tab(AGENT, "Agent", self.view_agent()).indicator(light(AGENT)));
        let active = if native {
            self.tab.clone()
        } else {
            AGENT.into()
        };
        Some(
            ui::tabbed_panel(
                ui::tabs(tabs, active, &Msg::Tab).key("settings-tabs"),
                Vec::new(),
                Vec::new(),
            )
            .variant("padded")
            .key("settings"),
        )
    }
}

impl Settings {
    fn reply(&mut self, tag: &str, result: Result<Value, services_sdk::Failure>) -> Vec<Cmd> {
        match tag {
            TAB => {
                if let Some(tab) = result
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    && [MODULES, SOURCES, AGENT].contains(&tab.as_str())
                {
                    self.tab = tab;
                }
                Vec::new()
            }
            tag if tag.starts_with(CHECK) => {
                if tag != format!("{CHECK}:{}", self.generation) {
                    return Vec::new();
                }
                self.checked(result)
            }
            LIST | CHANGE => self.changed(result),
            SYNC => self.synced(result),
            DIFF => self.compared(result),
            RESOLVE => self.resolved(result),
            OPEN => match result {
                Ok(_) => Vec::new(),
                Err(failure) => vec![self.report(
                    MODULES,
                    format!("Open source · ERROR · {}", failure.message),
                    "error",
                )],
            },
            UPDATE => {
                let batched = self.batched.take();
                let reported = match result {
                    Ok(value) => {
                        self.installed = self.installed.take().or_else(|| Some(String::new()));
                        self.updating = false;
                        // Installed, but the App could not reload itself: the Reload action retries.
                        match value["warning"].as_str() {
                            Some(warning) => vec![self.report(
                                MODULES,
                                format!("Install update · ERROR · {warning}"),
                                "error",
                            )],
                            None => vec![self.report(
                                MODULES,
                                "Update installed. Reload the extension to finish.".into(),
                                "ok",
                            )],
                        }
                    }
                    Err(failure) => {
                        self.updating = false;
                        self.installed = None;
                        vec![self.report(
                            MODULES,
                            format!("Install update · ERROR · {}", failure.message),
                            "error",
                        )]
                    }
                };
                // Update all ended with the App: its status leads with the modules it updated.
                match (batched, self.status.clone()) {
                    (Some((text, indicator)), Some((app, app_indicator))) => {
                        let indicator = match indicator {
                            "error" => indicator,
                            _ => app_indicator,
                        };
                        vec![self.report(MODULES, format!("{text} · {app}"), indicator)]
                    }
                    _ => reported,
                }
            }
            MODELS => self.models_loaded(result),
            SAVE_OPTIONS => {
                let (text, indicator) = outcome("New Agent chat settings", &result);
                vec![self.report(AGENT, text, indicator)]
            }
            ACCESS => {
                match result.map(serde_json::from_value::<Access>) {
                    Ok(Ok(access)) => self.access = access,
                    Ok(Err(error)) => {
                        return vec![self.report(
                            AGENT,
                            format!("Agent access · ERROR · {error}"),
                            "error",
                        )];
                    }
                    Err(failure) => {
                        return vec![self.report(
                            AGENT,
                            format!("Agent access · ERROR · {}", failure.message),
                            "error",
                        )];
                    }
                }
                self.load()
            }
            SAVE_ACCESS => {
                let (text, indicator) = outcome("Agent access", &result);
                vec![self.report(AGENT, text, indicator)]
            }
            MCP => match result {
                Ok(value) => {
                    self.mcp = Some(
                        value["servers"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|server| (text_of(server, "name"), text_of(server, "kind")))
                            .collect(),
                    );
                    Vec::new()
                }
                Err(failure) => {
                    self.mcp = Some(Vec::new());
                    vec![self.report(
                        AGENT,
                        format!("Load MCP servers · ERROR · {}", failure.message),
                        "error",
                    )]
                }
            },
            SYSTEM => match result {
                Ok(value) => {
                    let pairs = |key: &str| -> Vec<(String, String)> {
                        value[key]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|item| (text_of(item, "name"), text_of(item, "description")))
                            .collect()
                    };
                    self.system = Some(System {
                        skills: pairs("skills"),
                        agents: pairs("agents"),
                        instructions: value["instructions"].as_bool().unwrap_or(false),
                    });
                    Vec::new()
                }
                Err(failure) => {
                    self.system = Some(System::default());
                    vec![self.report(
                        AGENT,
                        format!(
                            "Load Copilot skills and agents · ERROR · {}",
                            failure.message
                        ),
                        "error",
                    )]
                }
            },
            _ => Vec::new(),
        }
    }

    fn ui(&mut self, msg: Msg, value: String) -> Vec<Cmd> {
        match msg {
            Msg::Tab => {
                self.tab = value;
                let mut commands = vec![cmd::kv_put("", TAB, &json!(self.tab), false)];
                commands.extend(self.load());
                commands
            }
            Msg::Check => self.check(true),
            Msg::UpdateAll => self.update_all(),
            Msg::Detail(key, detail) => {
                if !self.open.remove(&(key.clone(), detail)) {
                    self.open.insert((key, detail));
                }
                Vec::new()
            }
            Msg::Remove(key, id) => {
                self.confirming = Some((key, id));
                self.forget = false;
                Vec::new()
            }
            Msg::Forget => {
                self.forget = value == "true";
                Vec::new()
            }
            Msg::RemoveCancel => {
                self.confirming = None;
                Vec::new()
            }
            Msg::RemoveConfirm => {
                let Some((_, id)) = self.confirming.take() else {
                    return Vec::new();
                };
                let forgetting = self.forget.then(|| id.clone());
                self.change(
                    "Remove module",
                    cmd::modules_remove(CHANGE, &id, self.forget),
                    forgetting,
                )
            }
            Msg::Install(source, id, version) => {
                if id == APPLICATION_ID {
                    self.updating = true;
                    self.installed = Some(source.clone());
                    return vec![
                        cmd::app_update(UPDATE, &source, &version),
                        self.running(MODULES, "Install update"),
                    ];
                }
                self.change(
                    "Install module",
                    cmd::modules_install(CHANGE, &source, &id, &version),
                    None,
                )
            }
            Msg::Reload => vec![cmd::app_reload()],
            Msg::OpenSource(slug) => vec![cmd::sources_open(OPEN, &slug)],
            Msg::Status(slug) => {
                if !self.statuses.remove(&slug) {
                    self.statuses.insert(slug);
                }
                Vec::new()
            }
            Msg::Edit(index) => {
                self.editing = index.and_then(|index| {
                    Some(Edit {
                        index,
                        name: text(self.sources.get(index)?, "name"),
                        token: String::new(),
                    })
                });
                Vec::new()
            }
            Msg::EditField(field) => {
                if let Some(edit) = &mut self.editing {
                    match field {
                        EditField::Name => edit.name = value,
                        EditField::Token => edit.token = value,
                    }
                }
                Vec::new()
            }
            msg @ (Msg::EditSave | Msg::ClearToken) => {
                let Some(edit) = self.editing.clone() else {
                    return Vec::new();
                };
                let mut list = self.sources.clone();
                let Some(source) = list.get_mut(edit.index) else {
                    return Vec::new();
                };
                let operation = if matches!(msg, Msg::ClearToken) {
                    source["token"] = Value::Null;
                    "Clear GitHub token"
                } else {
                    source["name"] = json!(edit.name);
                    if !edit.token.trim().is_empty() {
                        source["token"] = json!(edit.token.trim());
                    }
                    "Edit source"
                };
                self.save(operation, list)
            }
            Msg::RemoveSource(index) => {
                self.removing = index;
                Vec::new()
            }
            Msg::RemoveSourceConfirm => {
                let Some(index) = self.removing.filter(|index| *index < self.sources.len()) else {
                    return Vec::new();
                };
                let mut list = self.sources.clone();
                list.remove(index);
                self.save("Remove source", list)
            }
            Msg::Adding(adding) => {
                self.draft = adding.then(|| Draft {
                    kind: "folder".into(),
                    ..Draft::default()
                });
                Vec::new()
            }
            Msg::Field(field) => {
                if let Some(draft) = &mut self.draft {
                    match field {
                        Field::Name => draft.name = value,
                        Field::Kind => draft.kind = value,
                        Field::Repository => draft.repository = value,
                        Field::Branch => draft.branch = value,
                        Field::Path => draft.path = value,
                        Field::Token => draft.token = value,
                    }
                }
                Vec::new()
            }
            Msg::Add => {
                let Some(draft) = self.draft.clone() else {
                    return Vec::new();
                };
                let entry = if draft.kind == "folder" {
                    json!({"name":draft.name,"kind":"folder","path":draft.path})
                } else {
                    let mut entry = json!({"name":draft.name,"kind":"github",
                        "repository":draft.repository,"branch":draft.branch,"path":draft.path});
                    if !draft.token.trim().is_empty() {
                        entry["token"] = json!(draft.token.trim());
                    }
                    entry
                };
                let mut list = self.sources.clone();
                list.push(entry);
                self.save("Add source", list)
            }
            Msg::Apply(slug) => self.change(
                "Apply source skills",
                cmd::sources_apply(CHANGE, &slug),
                None,
            ),
            Msg::Sync(slug) => {
                if self.busy.is_some() {
                    return Vec::new();
                }
                self.resolving = Some(Resolving {
                    name: self
                        .sources
                        .iter()
                        .find(|source| source["slug"] == slug.as_str())
                        .map(|source| text(source, "name"))
                        .unwrap_or_else(|| slug.clone()),
                    slug: slug.clone(),
                    queue: Vec::new(),
                    file: String::new(),
                    stale: Vec::new(),
                    text: String::new(),
                    sensitive: None,
                });
                self.busy = Some(("Sync source".into(), None));
                vec![
                    cmd::sources_sync(SYNC, &slug, false),
                    self.running(SOURCES, "Sync source"),
                ]
            }
            Msg::SendSensitive(send) => {
                let Some(resolving) = &mut self.resolving else {
                    return Vec::new();
                };
                let Some((_, resolution)) = resolving.sensitive.take() else {
                    return Vec::new();
                };
                if send {
                    self.busy = Some(("Sync source".into(), None));
                    let command = if resolution {
                        cmd::sources_resolve(
                            RESOLVE,
                            &resolving.slug,
                            &resolving.file,
                            &resolving.text,
                            true,
                        )
                    } else {
                        cmd::sources_sync(SYNC, &resolving.slug, true)
                    };
                    return vec![command, self.running(SOURCES, "Sync source")];
                }
                if !resolution {
                    self.resolving = None;
                    let mut commands =
                        vec![self.report(SOURCES, "Sync source · Cancelled".into(), "warning")];
                    commands.extend(self.refresh());
                    return commands;
                }
                resolving
                    .stale
                    .push(format!("{} was not saved", resolving.file));
                if resolving.queue.is_empty() {
                    self.sync_done()
                } else {
                    self.next_conflict()
                }
            }
            Msg::Model => self.choose(Options {
                model: Some(value),
                reasoning_effort: None,
            }),
            Msg::Reasoning => match value.parse::<f64>() {
                Ok(level) if level >= 0.0 => self.reasoning(level as usize),
                _ => Vec::new(),
            },
            Msg::Level => match value.parse::<f64>() {
                Ok(level) if (0.0..=MAX_ACCESS_LEVEL as f64).contains(&level) => {
                    let mut access = self.access.clone();
                    access.level = level as u8;
                    self.save_access(access)
                }
                _ => Vec::new(),
            },
            Msg::PageActions => {
                let mut access = self.access.clone();
                access.page_actions = if value == "true" {
                    PageActions::Action
                } else {
                    PageActions::Document
                };
                self.save_access(access)
            }
            Msg::WebData | Msg::ReadDirectories | Msg::Shell | Msg::Write => {
                let mut access = self.access.clone();
                let choice = if value == "true" {
                    Confirm::Ask
                } else {
                    Confirm::Allow
                };
                match msg {
                    Msg::WebData => access.web_data = choice,
                    Msg::ReadDirectories => access.read_directories = choice,
                    Msg::Shell => access.shell = choice,
                    _ => access.write = choice,
                }
                self.save_access(access)
            }
            Msg::Mcp(name) => {
                let mut access = self.access.clone();
                if value == "true" {
                    if !access.mcp_servers.contains(&name) {
                        access.mcp_servers.push(name);
                    }
                } else {
                    access.mcp_servers.retain(|server| server != &name);
                }
                self.save_access(access)
            }
            Msg::Skill(name) => {
                let mut access = self.access.clone();
                access.off_skills.retain(|off| off != &name);
                if value != "true" {
                    access.off_skills.push(name);
                }
                self.save_access(access)
            }
            Msg::SubAgent(name) => {
                let mut access = self.access.clone();
                access.off_agents.retain(|off| off != &name);
                if value != "true" {
                    access.off_agents.push(name);
                }
                self.save_access(access)
            }
            Msg::Instructions => {
                let mut access = self.access.clone();
                access.off_instructions = value != "true";
                self.save_access(access)
            }
        }
    }

    fn view_modules(&self) -> Vec<ui::Node> {
        let updates = self.check.as_ref().is_some_and(|check| {
            let app_version = check["installed"][APPLICATION_ID]["version"].as_str();
            rows(check)
                .iter()
                .any(|row| row.update(app_version).is_some())
        });
        let mut body = vec![
            ui::row(vec![
                ui::heading("Modules").key("settings-modules-title"),
                ui::spacer().key("settings-modules-spacer"),
                ui::button("Update all", &Msg::UpdateAll)
                    .variant("tab")
                    .key("settings-modules-update-all")
                    .title("Updates every installed module that has a newer version; installs nothing new")
                    .disabled(
                        !updates
                            || self.checking
                            || self.busy.is_some()
                            || self.updating
                            || self.batch.is_some()
                            || self.installed.is_some(),
                    ),
                ui::button("Check for updates", &Msg::Check)
                    .variant("tab")
                    .key("settings-modules-check")
                    .disabled(self.checking || self.batch.is_some()),
            ])
            .key("settings-modules-head"),
        ];
        let Some(check) = self.check.as_ref().filter(|check| !check.is_null()) else {
            let hint = match &self.check {
                Some(_) => "Modules and their sources need the native host.",
                None if self.checking => "Checking the sources…",
                None => "Check the sources to see the modules.",
            };
            body.push(
                ui::text(hint)
                    .variant("muted")
                    .key("settings-modules-empty"),
            );
            return body;
        };
        let app_version = check["installed"][APPLICATION_ID]["version"].as_str();
        let rows = rows(check);
        if rows.is_empty() {
            body.push(
                ui::text("Check the sources to see the modules.")
                    .variant("muted")
                    .key("settings-modules-empty"),
            );
            return body;
        }
        let table = rows
            .iter()
            .map(|row| {
                let (cells, details) = self.view_row(row, app_version);
                ui::TableRow::new(format!("settings-module-{}", row.key()), cells).detail(details)
            })
            .collect();
        body.push(
            ui::table(
                ["Name", "Source", "Version", "New version", ""]
                    .map(str::to_owned)
                    .to_vec(),
                table,
            )
            .widths(vec![26, 14, 11, 13, 0])
            .variant("roomy")
            .key("settings-modules"),
        );
        body
    }

    fn view_source_link(&self, row: &Row) -> ui::Node {
        let Some(source) = row.source else {
            return ui::text("—").key(format!("settings-module-source-{}", row.key()));
        };
        let name = text(source, "name");
        if source["kind"] == "folder" {
            let slug = row.slug.unwrap_or_default().to_owned();
            return ui::link(name, &Msg::OpenSource(slug))
                .title(text(source, "path"))
                .key(format!("settings-module-source-{}", row.key()));
        }
        let repository = text(source, "repository");
        let branch = source["branch"].as_str();
        let url = match source["path"].as_str() {
            Some(path) => format!(
                "https://github.com/{repository}/tree/{}/{path}",
                branch.unwrap_or("HEAD")
            ),
            None => match branch {
                Some(branch) => format!("https://github.com/{repository}/tree/{branch}"),
                None => format!("https://github.com/{repository}"),
            },
        };
        ui::anchor(name, url).key(format!("settings-module-source-{}", row.key()))
    }

    /// A module row's cells, and what shows under the table for it.
    fn view_row(&self, row: &Row, app_version: Option<&str>) -> (Vec<ui::Node>, Vec<ui::Node>) {
        let key = row.key();
        let id = |name: &str| format!("settings-module-{name}-{key}");
        let shown = |detail| self.open.contains(&(key.clone(), detail));
        let slug = row.slug.unwrap_or_default().to_owned();
        let version = row
            .installed
            .and_then(|installed| installed["version"].as_str());
        let error = row
            .installed
            .and_then(|installed| installed["error"].as_str());
        let base = if row.app() { app_version } else { version };
        let newest = row.newest().filter(|offer| {
            let offered = offer["version"].as_str().unwrap_or_default();
            match base {
                Some(base) if row.app() || row.installed.is_some() => newer(offered, base),
                _ => true,
            }
        });
        let new_version = newest
            .and_then(|offer| offer["version"].as_str())
            .unwrap_or_default()
            .to_owned();
        let unsupported = row
            .newest()
            .is_none()
            .then(|| row.offers.first()?["unsupported"].as_str())
            .flatten();
        let confirming = self
            .confirming
            .as_ref()
            .is_some_and(|(confirming, _)| *confirming == key);
        let reload = row.app() && self.installed.as_deref() == row.slug && !self.updating;
        let installed_app = row.app() && self.installed.is_some();
        let busy = self.busy.is_some() || self.updating || installed_app;
        let mut actions = Vec::new();
        let install = Msg::Install(slug.clone(), row.id.to_owned(), new_version.clone());
        if reload || (installed_app && self.installed.as_deref() == Some("")) {
            actions.push(
                ui::button("Reload extension", &Msg::Reload)
                    .variant("tab")
                    .key(id("reload")),
            );
        } else if newest.is_some() && row.installed.is_some() {
            actions.push(
                ui::button("Update", &install)
                    .variant("tab")
                    .key(id("update"))
                    .disabled(busy),
            );
        } else if newest.is_some() {
            actions.push(
                ui::button("Install", &install)
                    .variant("tab")
                    .key(id("install"))
                    .disabled(busy),
            );
        }
        if row.installed.is_some() {
            let remove = ui::button("Remove", &Msg::Remove(key.clone(), row.id.to_owned()))
                .variant("tab")
                .key(id("remove"))
                .disabled(self.busy.is_some() || confirming || row.app());
            actions.push(if row.app() {
                remove.title("The application can't be removed")
            } else {
                remove
            });
        }
        let version_cell = if row.installed.is_some() {
            let link = ui::link(
                version.unwrap_or("failed"),
                &Msg::Detail(key.clone(), Detail::Notes),
            )
            .title("Release notes")
            .key(id("version"));
            if error.is_some() {
                link.variant("link danger")
            } else {
                link
            }
        } else {
            ui::text("—").key(id("version"))
        };
        let new_cell = if newest.is_some() {
            ui::link(&new_version, &Msg::Detail(key.clone(), Detail::NewNotes))
                .title("Release notes")
                .key(id("new-version"))
        } else {
            ui::text("")
        };
        let cells = vec![
            ui::link(row.title(), &Msg::Detail(key.clone(), Detail::Description))
                .title("Description")
                .key(id("name")),
            self.view_source_link(row),
            version_cell,
            new_cell,
            ui::row(actions).variant("end nowrap"),
        ];
        let mut extra = Vec::new();
        if let Some(error) = error {
            extra.push(ui::text(error).variant("danger").key(id("error")));
        }
        if let Some(reason) = unsupported {
            extra.push(ui::text(reason).variant("muted").key(id("unsupported")));
        }
        let detail = |name: &str, text: &str| {
            let text = if text.trim().is_empty() {
                "No details."
            } else {
                text
            };
            ui::text(text).variant("muted").key(id(name))
        };
        if shown(Detail::Description) {
            extra.push(detail("description", row.description()));
        }
        if shown(Detail::Notes) {
            let notes = row
                .installed
                .and_then(|installed| installed["notes"].as_str())
                .unwrap_or_default();
            extra.push(detail("notes", notes));
        }
        if shown(Detail::NewNotes) {
            let notes = newest
                .and_then(|offer| offer["notes"].as_str())
                .unwrap_or_default();
            extra.push(detail("new-notes", notes));
        }
        if confirming {
            extra.push(
                ui::column(vec![
                    ui::text(format!(
                        "Remove module \"{}\"? Its consoles, checks, history, templates and hints are kept and come back when it is installed again.",
                        row.title()
                    ))
                    .variant("muted"),
                    ui::row(vec![
                        ui::checkbox(
                            "Delete them too, in every session",
                            self.forget,
                            &Msg::Forget,
                        )
                        .key("settings-module-forget"),
                        ui::spacer(),
                        ui::button("Remove", &Msg::RemoveConfirm)
                            .variant("tab")
                            .key("settings-module-remove-confirm")
                            .disabled(self.busy.is_some()),
                        ui::button("Cancel", &Msg::RemoveCancel)
                            .variant("tab")
                            .key("settings-module-remove-cancel"),
                    ]),
                ])
                .key("settings-module-confirm"),
            );
        }
        (cells, extra)
    }

    fn view_sources(&self) -> Vec<ui::Node> {
        let busy = self.busy.is_some();
        let mut body = vec![ui::heading("Sources")];
        if let Some(warning) = &self.warning {
            body.push(
                ui::text(warning.clone())
                    .variant("warning")
                    .key("sources-warning"),
            );
        }
        let mut rows = vec![ui::TableRow::new(
            "source-local",
            vec![
                ui::text("Local").variant("bold").key("source-local-name"),
                ui::text("—").variant("muted"),
                ui::text("Saved as you edit").variant("muted"),
                ui::row(vec![
                    ui::button("Edit", &Msg::Edit(None))
                        .variant("tab")
                        .title("Local can't be configured")
                        .key("source-edit-local")
                        .disabled(true),
                    ui::button("Remove", &Msg::RemoveSource(None))
                        .variant("tab")
                        .title("Local can't be removed")
                        .key("source-remove-local")
                        .disabled(true),
                ])
                .variant("end nowrap"),
            ],
        )];
        rows.extend(
            self.sources
                .iter()
                .enumerate()
                .map(|(index, source)| self.view_source(index, source, busy)),
        );
        body.push(
            ui::table(
                ["Name", "Updated", "Status", "Action"]
                    .map(str::to_owned)
                    .to_vec(),
                rows,
            )
            .widths(vec![26, 18, 26, 0])
            .variant("roomy")
            .key("sources"),
        );
        if let Some(draft) = &self.draft {
            body.push(self.view_draft(draft, busy));
        }
        let mut actions = Vec::new();
        if self.draft.is_none() {
            actions.push(
                ui::button("Add source…", &Msg::Adding(true))
                    .variant("tab")
                    .key("source-add")
                    .disabled(busy || !self.sources_loaded),
            );
        }
        actions.push(
            ui::button(
                if self.checking {
                    "Checking…"
                } else {
                    "Check now"
                },
                &Msg::Check,
            )
            .variant("tab")
            .key("sources-check")
            .disabled(self.checking),
        );
        let checked_at = self
            .check
            .as_ref()
            .and_then(|check| check["sources"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|source| source["checkedAt"].as_f64())
            .reduce(f64::max);
        if let Some(at) = checked_at {
            actions.push(
                ui::text(format!("Checked {}", self.date(&json!(at))))
                    .variant("muted")
                    .key("sources-checked"),
            );
        }
        body.push(ui::row(actions));
        vec![ui::column(body).variant("loose").key("source-settings")]
    }

    /// The last check of source `slug`.
    fn source_check(&self, slug: &str) -> Option<&Value> {
        self.check
            .as_ref()
            .and_then(|check| check["sources"].as_array())
            .and_then(|sources| sources.iter().find(|source| source["slug"] == slug))
    }

    /// A source's row: name, when it last synced with Local or applied its skills, its state
    /// and the actions; its place and what needs attention go under it.
    fn view_source(&self, index: usize, source: &Value, busy: bool) -> ui::TableRow {
        let slug = text(source, "slug");
        let name = text(source, "name");
        let id = |part: &str| format!("source-{part}-{slug}");
        let checked = self.source_check(&slug);
        let updated = [
            &source["syncedAt"],
            &source["applied"]["at"],
            checked.map_or(&Value::Null, |checked| &checked["syncedAt"]),
            checked.map_or(&Value::Null, |checked| &checked["appliedAt"]),
        ]
        .into_iter()
        .filter_map(Value::as_f64)
        .reduce(f64::max);
        let skills_pending = checked.is_some_and(|checked| {
            checked["skills"] == true
                && (checked["applied"] != true
                    || checked["changes"].as_array().is_some_and(|c| !c.is_empty()))
        });
        let sync_state = checked
            .and_then(|checked| checked["sync"]["state"].as_str())
            .unwrap_or("same");
        let (mut status, variant) = match checked {
            None if self.checking => ("Checking…".to_owned(), "muted"),
            None => ("Not checked yet".to_owned(), "muted"),
            Some(checked) if checked["error"].is_string() => ("Error".to_owned(), "danger"),
            Some(_) => match sync_state {
                "local" => ("Local changed".to_owned(), ""),
                "source" => ("Source changed".to_owned(), ""),
                "both" => ("Both changed".to_owned(), ""),
                "conflict" => ("Conflicts".to_owned(), "danger"),
                _ => ("In sync".to_owned(), "muted"),
            },
        };
        if skills_pending {
            status.push_str(" · skills to apply");
        }
        let mut actions = Vec::new();
        if checked.is_some() && sync_state != "same" {
            let label = if sync_state == "conflict" {
                "Resolve conflicts…"
            } else {
                "Sync"
            };
            actions.push(
                ui::button(label, &Msg::Sync(slug.clone()))
                    .variant("tab")
                    .key(id("sync"))
                    .disabled(busy),
            );
        }
        if skills_pending {
            actions.push(
                ui::button("Apply", &Msg::Apply(slug.clone()))
                    .variant("tab")
                    .title("Apply the source's skills")
                    .key(id("apply"))
                    .disabled(busy),
            );
        }
        actions.extend([
            ui::button("Edit", &Msg::Edit(Some(index)))
                .variant("tab")
                .key(id("edit"))
                .disabled(busy),
            ui::button("Remove", &Msg::RemoveSource(Some(index)))
                .variant("tab")
                .key(id("remove"))
                .disabled(busy || self.removing == Some(index)),
        ]);
        let findings = checked
            .map(|checked| self.view_check(checked, sync_state, skills_pending, &id))
            .unwrap_or_default();
        let status = if findings.is_empty() {
            ui::text(status).variant(variant)
        } else {
            ui::link(status, &Msg::Status(slug.clone()))
                .variant(format!("link {variant}"))
                .title("What changed")
        };
        let cells = vec![
            ui::text(name.clone()).variant("bold").key(id("name")),
            ui::text(updated.map_or_else(|| "—".to_owned(), |at| self.date(&json!(at))))
                .variant("muted")
                .key(id("updated")),
            status.key(id("status")),
            ui::row(actions).variant("end nowrap"),
        ];
        let mut detail = vec![
            ui::text(location(source))
                .variant("muted truncate")
                .title(location(source))
                .key(id("location")),
        ];
        if let Some(edit) = self.editing.as_ref().filter(|edit| edit.index == index) {
            detail.push(self.view_edit(edit, source, busy, &id));
        }
        if let Some((keys, _)) = self
            .resolving
            .as_ref()
            .filter(|resolving| resolving.slug == slug)
            .and_then(|resolving| resolving.sensitive.as_ref())
        {
            detail.push(
                ui::column(vec![
                    ui::text(format!(
                        "Sync sends values of these Dictionary variables to \"{name}\" on GitHub, where everyone with access to the repository can read them: {}",
                        keys.join(", ")
                    ))
                    .key(id("sensitive-keys")),
                    ui::row(vec![
                        ui::button("Send anyway", &Msg::SendSensitive(true))
                            .variant("tab")
                            .key(id("sensitive-send"))
                            .disabled(busy),
                        ui::button("Cancel", &Msg::SendSensitive(false))
                            .variant("tab")
                            .key(id("sensitive-cancel")),
                    ]),
                ])
                .variant("warning")
                .key(id("sensitive")),
            );
        }
        if self.removing == Some(index) {
            detail.push(ui::column(vec![
                ui::text(format!("Remove source \"{name}\"? Its applied settings and skills are removed; modules installed from it stay."))
                    .variant("muted"),
                ui::row(vec![
                    ui::button("Remove", &Msg::RemoveSourceConfirm)
                        .variant("tab")
                        .key(id("remove-confirm"))
                        .disabled(busy),
                    ui::button("Cancel", &Msg::RemoveSource(None))
                        .variant("tab")
                        .key(id("remove-cancel")),
                ]),
            ]));
        }
        if !findings.is_empty() && self.statuses.contains(&slug) {
            detail.push(ui::column(findings).variant("well").key(id("findings")));
        }
        ui::TableRow::new(format!("source-{slug}"), cells).detail(detail)
    }

    fn view_edit(
        &self,
        edit: &Edit,
        source: &Value,
        busy: bool,
        id: &dyn Fn(&str) -> String,
    ) -> ui::Node {
        let mut lines = vec![
            ui::field(
                "Name",
                ui::input(Some(edit.name.clone()), "Name", &Msg::EditSave)
                    .on_input(&Msg::EditField(EditField::Name))
                    .key(id("name-input")),
            )
            .variant("grid"),
        ];
        let token_set = source["tokenSet"] == true;
        if source["kind"] == "github" {
            lines.push(
                ui::field(
                    "GitHub token",
                    ui::input(
                        Some(edit.token.clone()),
                        if token_set {
                            "Saved; enter another to replace it"
                        } else {
                            "Optional"
                        },
                        &Msg::EditSave,
                    )
                    .on_input(&Msg::EditField(EditField::Token))
                    .variant("secret")
                    .key(id("token")),
                )
                .variant("grid"),
            );
            lines.push(ui::text(TOKEN_HINT).variant("muted"));
        }
        let mut buttons = vec![
            ui::button("Save", &Msg::EditSave)
                .variant("tab")
                .key(id("edit-save"))
                .disabled(busy),
        ];
        if token_set {
            buttons.push(
                ui::button("Clear token", &Msg::ClearToken)
                    .variant("tab")
                    .key(id("token-clear"))
                    .disabled(busy),
            );
        }
        buttons.push(
            ui::button("Cancel", &Msg::Edit(None))
                .variant("tab")
                .key(id("edit-cancel")),
        );
        lines.push(ui::row(buttons));
        ui::column(lines).variant("loose").key(id("edit-form"))
    }

    /// What the last check of a source found that needs attention.
    fn view_check(
        &self,
        checked: &Value,
        sync_state: &str,
        skills_pending: bool,
        id: &dyn Fn(&str) -> String,
    ) -> Vec<ui::Node> {
        let mut lines = Vec::new();
        if let Some(error) = checked["error"].as_str() {
            lines.push(ui::text(error).variant("danger").key(id("error")));
        }
        let name = text(checked, "name");
        let note = match sync_state {
            "local" => format!("Changes in Local not in {name} yet"),
            "source" => format!("Changes in {name} not in Local yet"),
            "both" => format!("Changes in Local and in {name}"),
            "conflict" => format!("Conflicts between Local and {name}"),
            _ => String::new(),
        };
        if !note.is_empty() {
            let files: Vec<String> = checked["sync"]["files"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|file| text(file, "file"))
                .collect();
            lines.push(
                ui::text(format!("{note}: {}", files.join(", ")))
                    .variant(if sync_state == "conflict" {
                        "danger"
                    } else {
                        "muted"
                    })
                    .key(id("sync-state")),
            );
        }
        if skills_pending {
            let mut list = vec![
                ui::text(if checked["applied"] == true {
                    "Skills changed:"
                } else {
                    "Skills not applied yet:"
                })
                .variant("muted"),
            ];
            for change in checked["changes"].as_array().into_iter().flatten() {
                list.push(
                    ui::column(vec![ui::text(format!(
                        "{} {} {}",
                        text(change, "kind"),
                        text(change, "key"),
                        text(change, "change")
                    ))])
                    .variant("indent"),
                );
            }
            lines.push(ui::column(list).key(id("changes")));
        }
        let problems: Vec<ui::Node> = checked["problems"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|problem| ui::text(problem.as_str().unwrap_or_default()).variant("warning"))
            .collect();
        if !problems.is_empty() {
            lines.push(ui::column(problems).key(id("problems")));
        }
        lines
    }

    fn view_draft(&self, draft: &Draft, busy: bool) -> ui::Node {
        let field = |field: Field, key: &str, label: &str, value: &str, placeholder: &str| {
            ui::field(
                label,
                ui::input(Some(value.to_owned()), placeholder, &Msg::Field(field))
                    .on_input(&Msg::Field(field))
                    .key(format!("source-add-{key}")),
            )
            .variant("grid")
        };
        let github = draft.kind != "folder";
        let mut lines = vec![
            field(Field::Name, "name", "Name", &draft.name, "Team"),
            ui::field(
                "Kind",
                ui::select(
                    vec![
                        ui::Choice::new("github", "GitHub repository"),
                        ui::Choice::new("folder", "Folder"),
                    ],
                    draft.kind.clone(),
                    &Msg::Field(Field::Kind),
                )
                .key("source-add-kind"),
            )
            .variant("grid"),
        ];
        if github {
            lines.push(field(
                Field::Repository,
                "repository",
                "Repository",
                &draft.repository,
                "owner/repo",
            ));
            lines.push(field(
                Field::Branch,
                "branch",
                "Branch",
                &draft.branch,
                "default branch",
            ));
            lines.push(field(
                Field::Path,
                "path",
                "Folder in it",
                &draft.path,
                "repository root",
            ));
            lines.push(
                ui::field(
                    "GitHub token",
                    ui::input(
                        Some(draft.token.clone()),
                        "Optional",
                        &Msg::Field(Field::Token),
                    )
                    .on_input(&Msg::Field(Field::Token))
                    .variant("secret")
                    .key("source-add-token"),
                )
                .variant("grid"),
            );
            lines.push(ui::text(TOKEN_HINT).variant("muted"));
        } else {
            lines.push(field(
                Field::Path,
                "path",
                "Folder",
                &draft.path,
                "/path/to/folder",
            ));
        }
        lines.push(ui::row(vec![
            ui::button("Add", &Msg::Add)
                .variant("tab")
                .key("source-add-save")
                .disabled(busy),
            ui::button("Cancel", &Msg::Adding(false))
                .variant("tab")
                .key("source-add-cancel"),
        ]));
        ui::column(lines).variant("loose").key("source-add-form")
    }

    fn view_agent(&self) -> Vec<ui::Node> {
        vec![
            ui::column(self.view_models())
                .variant("group")
                .key("agent-settings-chats"),
            ui::column(self.view_access())
                .variant("group")
                .key("agent-settings-access"),
        ]
    }

    fn view_models(&self) -> Vec<ui::Node> {
        let mut body = vec![ui::heading("New Agent chats")];
        let Some(catalog) = &self.catalog else {
            body.push(
                ui::text(if self.loading_models {
                    "Loading Copilot models…"
                } else {
                    "Copilot models are not loaded."
                })
                .variant("muted")
                .key("agent-models-loading"),
            );
            return body;
        };
        let current = self.model_id();
        let mut choices: Vec<ui::Choice> = catalog
            .models
            .iter()
            .filter(|model| model.enabled)
            .map(|model| {
                ui::Choice::new(model.id.clone(), model.name.clone()).detail(category(model))
            })
            .collect();
        if !choices.iter().any(|choice| choice.value == current) {
            let label = if current == FUSION_MODEL_ID {
                FUSION_MODEL_NAME.to_owned()
            } else {
                current.clone()
            };
            choices.insert(0, ui::Choice::new(current.clone(), label));
        }
        body.push(
            ui::combobox(choices, current, &Msg::Model)
                .empty_text("No matching models")
                .label("Model")
                .key("agent-model-input"),
        );
        let efforts = self.efforts();
        let level = self.reasoning_level();
        let value = match level {
            Some(index) => efforts[index].clone(),
            None if efforts.is_empty() => "Not supported".into(),
            None => "Default".into(),
        };
        let default_index = self
            .default_effort()
            .and_then(|default| efforts.iter().position(|effort| effort == default));
        let mut value = vec![ui::text(value).variant("bold")];
        if level.is_some() && level == default_index {
            value.push(ui::text(" · default").variant("muted small"));
        }
        body.push(ui::row(vec![
            ui::text("Reasoning"),
            ui::spacer(),
            ui::row(value)
                .variant("nowrap")
                .key("agent-reasoning-value"),
        ]));
        let mut slider = ui::slider(
            0.0,
            efforts.len().saturating_sub(1) as f64,
            1.0,
            level.unwrap_or_default() as f64,
            &Msg::Reasoning,
        )
        .labels(efforts.to_vec())
        .disabled(efforts.is_empty())
        .key("agent-reasoning");
        if let Some(index) = default_index {
            slider = slider.marker(index as u32, "Model default");
        }
        body.push(slider);
        body
    }

    fn view_access(&self) -> Vec<ui::Node> {
        let access = &self.access;
        let level = access.level as usize;
        let ask = |label: &str, value: Confirm, msg: Msg, key: &str| {
            ui::checkbox(label, value == Confirm::Ask, &msg).key(key.to_owned())
        };
        let (summary, mut options) = match level {
            0 => (
                "The Agent sees only this application: Console checks and the inspected page. It has no internet, files, skills or MCP servers.",
                vec![
                    ui::checkbox(
                        "Ask before every page action (forms, clicks), not once per page",
                        access.page_actions == PageActions::Action,
                        &Msg::PageActions,
                    )
                    .key("agent-access-page-actions"),
                ],
            ),
            1 => (
                "The Agent gets data from the internet on its own: documentation, issues, changelogs and other public pages, including requests with parameters in the link. It does not control your open page and does not see your logins or cookies. Plain requests need no confirmation.",
                vec![ask(
                    "Ask before sending data out (a link with parameters, a fragment or credentials)",
                    access.web_data,
                    Msg::WebData,
                    "agent-access-web-data",
                )],
            ),
            2 => (
                "The Agent can use what your Copilot has on this computer: skills, custom agents, instructions and MCP servers. Turn off what it must not use. MCP servers use your Copilot sign-ins, so the Agent acts as you there.",
                self.view_tools(),
            ),
            3 => (
                "The Agent gets access to the file system, read-only: it can read any file you can read, but cannot change anything.",
                vec![ask(
                    "Ask before reading a new folder (and its subfolders)",
                    access.read_directories,
                    Msg::ReadDirectories,
                    "agent-access-read",
                )],
            ),
            _ => (
                "The Agent can run shell commands and create or change files.",
                vec![
                    ask(
                        "Ask before running shell commands",
                        access.shell,
                        Msg::Shell,
                        "agent-access-shell",
                    ),
                    ask(
                        "Ask before writing or editing files",
                        access.write,
                        Msg::Write,
                        "agent-access-write",
                    ),
                ],
            ),
        };
        let mut body = vec![
            ui::heading("Agent access"),
            ui::row(vec![
                ui::text("Level"),
                ui::spacer(),
                ui::text(format!("{level} · {}", ACCESS_LEVELS[level]))
                    .variant("bold")
                    .key("agent-access-value"),
            ]),
            ui::slider(0.0, MAX_ACCESS_LEVEL as f64, 1.0, level as f64, &Msg::Level)
                .labels(
                    ACCESS_LEVELS
                        .iter()
                        .map(|name| (*name).to_owned())
                        .collect(),
                )
                .marker(0, "Default")
                .key("agent-access-level"),
            ui::text(summary)
                .variant("muted")
                .key("agent-access-summary"),
        ];
        body.append(&mut options);
        body
    }

    fn view_tools(&self) -> Vec<ui::Node> {
        let access = &self.access;
        let section = |title: &str| ui::text(title.to_owned()).variant("bold");
        let mut nodes = vec![section("Skills")];
        match &self.system {
            None => nodes.push(ui::text("Loading skills…").variant("muted")),
            Some(system) if system.skills.is_empty() => {
                nodes.push(ui::text("Copilot has no skills configured.").variant("muted"))
            }
            Some(system) => nodes.extend(system.skills.iter().map(|(name, description)| {
                ui::checkbox(
                    name.clone(),
                    !access.off_skills.contains(name),
                    &Msg::Skill(name.clone()),
                )
                .title(description.clone())
                .key(format!("agent-access-skill-{name}"))
            })),
        }
        nodes.push(section("Custom agents"));
        match &self.system {
            None => nodes.push(ui::text("Loading agents…").variant("muted")),
            Some(system) if system.agents.is_empty() => {
                nodes.push(ui::text("Copilot has no custom agents configured.").variant("muted"))
            }
            Some(system) => nodes.extend(system.agents.iter().map(|(name, description)| {
                ui::checkbox(
                    name.clone(),
                    !access.off_agents.contains(name),
                    &Msg::SubAgent(name.clone()),
                )
                .title(description.clone())
                .key(format!("agent-access-agent-{name}"))
            })),
        }
        nodes.push(section("Instructions"));
        nodes.push(match &self.system {
            Some(system) if system.instructions => ui::checkbox(
                "Your Copilot instructions (copilot-instructions.md)",
                !access.off_instructions,
                &Msg::Instructions,
            )
            .key("agent-access-instructions"),
            Some(_) => ui::text("Copilot has no custom instructions.").variant("muted"),
            None => ui::text("Loading instructions…").variant("muted"),
        });
        nodes.push(section("MCP servers"));
        nodes.extend(self.view_servers());
        nodes
    }

    fn view_servers(&self) -> Vec<ui::Node> {
        let Some(servers) = &self.mcp else {
            return vec![ui::text("Loading MCP servers…").variant("muted")];
        };
        if servers.is_empty() {
            return vec![
                ui::text("No MCP servers are configured for Copilot (mcp-config.json).")
                    .variant("muted"),
            ];
        }
        servers
            .iter()
            .map(|(name, kind)| {
                ui::checkbox(
                    format!("{name} · {kind}"),
                    self.access.mcp_servers.contains(name),
                    &Msg::Mcp(name.clone()),
                )
                .key(format!("agent-access-mcp-{name}"))
            })
            .collect()
    }
}
