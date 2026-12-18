//! The Templates panel: per service and section, `@name(params) description` templates that
//! completion inserts. They are the Local source's `templates.json`
//! (`{service: {section: text}}`), saved as they are edited; sources sync with it in
//! Settings. Service and section `*` (the Global tab) hold the templates every live call
//! `{{@name(...)}}` may use. Every edit is saved; a definition with an error only shows it
//! in the status and is skipped until fixed.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use services_contracts::templates::{self, Library};
use services_sdk::{Cmd, Event, Module, Subscriptions, cmd, ui};
use std::collections::{BTreeMap, BTreeSet};

const SOURCES: &str = "local";
const DOCUMENT: &str = "document";
const FILE: &str = "templates.json";
/// The lock the windows that save the file share.
const LOCK: &str = "templates";
const FRESH: &str = "fresh";
const SAVE: &str = "save";
const TAB: &str = "templates-section-";
/// The global templates' service and section.
const ALL: &str = "*";
/// The tab (and selection) of the global templates, stored under service and section `*`.
const GLOBAL: &str = "@global";
const HINT: &str = "\\@ = @";

/// The status line text: what happened, then the escaping hint.
fn said(text: &str) -> String {
    format!("{text} · {HINT}")
}

/// The tab and editor title of a section.
fn title(section: &str) -> String {
    match section {
        GLOBAL => "Global".to_owned(),
        _ => section.to_owned(),
    }
}

#[derive(Serialize, Deserialize)]
pub enum Msg {
    Section(String),
    Edit,
}

#[derive(Default)]
pub struct Templates {
    service: String,
    sections: Vec<String>,
    /// The selected section of each service.
    selected: BTreeMap<String, String>,
    /// Every section, as saved.
    library: Library,
    /// The (service, section)s edited since the last save.
    edited: BTreeSet<(String, String)>,
    /// The (service, section)s the save under way writes.
    writing: BTreeSet<(String, String)>,
    /// A save is under way: further edits wait for it.
    saving: bool,
}

impl Templates {
    /// Takes the service with its sections and the Local file (`[{source, text}]`) directly
    /// (tests).
    pub fn with(service: &str, sections: &[&str], files: Value) -> Self {
        let mut templates = Self {
            service: service.into(),
            sections: sections
                .iter()
                .map(|section| (*section).to_owned())
                .collect(),
            ..Self::default()
        };
        templates.read(&files);
        templates
    }

    fn read(&mut self, files: &Value) {
        self.library = files
            .as_array()
            .and_then(|files| files.last())
            .and_then(|file| serde_json::from_str(file["text"].as_str()?).ok())
            .unwrap_or_default();
    }

    /// Every section completion uses.
    pub fn library(&self) -> Library {
        self.library.clone()
    }

    /// The tabs: the service's sections, then the global one.
    fn tabs(&self) -> Vec<String> {
        let mut tabs = self.sections.clone();
        tabs.push(GLOBAL.to_owned());
        tabs
    }

    /// The selected tab.
    fn section(&self) -> String {
        let tabs = self.tabs();
        self.selected
            .get(&self.service)
            .filter(|section| tabs.contains(section))
            .or(tabs.first())
            .cloned()
            .unwrap_or_default()
    }

    /// The library service and section the selected tab edits.
    fn scope(&self) -> (String, String) {
        match self.section().as_str() {
            GLOBAL => (ALL.to_owned(), ALL.to_owned()),
            section => (self.service.clone(), section.to_owned()),
        }
    }

    fn saved(&self, service: &str, section: &str) -> String {
        self.library
            .get(service)
            .and_then(|sections| sections.get(section))
            .cloned()
            .unwrap_or_default()
    }

    fn shown(&self) -> String {
        let (service, section) = self.scope();
        self.saved(&service, &section)
    }

    fn contribution(&self) -> Cmd {
        cmd::contribute(&json!({ "templates": self.library() }))
    }

    /// Saves the edits: every window edits the same file, so under a shared lock the edited
    /// sections go into the file read afresh, keeping what other windows saved.
    fn save(&mut self) -> Vec<Cmd> {
        if self.saving || self.edited.is_empty() {
            return Vec::new();
        }
        self.saving = true;
        vec![cmd::lock(LOCK, LOCK)]
    }

    /// Takes the file read, keeping the edits not saved yet.
    fn reread(&mut self, files: &Value) {
        let mine = std::mem::take(&mut self.library);
        self.read(files);
        for (service, section) in self.edited.iter().chain(&self.writing) {
            let text = mine
                .get(service)
                .and_then(|sections| sections.get(section))
                .cloned()
                .unwrap_or_default();
            self.library
                .entry(service.clone())
                .or_default()
                .insert(section.clone(), text);
        }
    }

    /// The file read under the lock: the edits go into it.
    fn write(&mut self, files: &Value) -> Vec<Cmd> {
        self.writing = std::mem::take(&mut self.edited);
        self.reread(files);
        let text = serde_json::to_string_pretty(&self.library).unwrap_or_default();
        vec![cmd::sources_write(SAVE, FILE, &text), self.contribution()]
    }

    /// The save ended: the lock goes; after a failure the edits wait for the next one.
    fn saved_file(&mut self, failure: Option<String>) -> Vec<Cmd> {
        self.saving = false;
        let writing = std::mem::take(&mut self.writing);
        let mut commands = vec![cmd::unlock(LOCK)];
        if let Some(failure) = failure {
            self.edited.extend(writing);
            commands.push(cmd::status(&said(&format!("ERROR: {failure}")), "error"));
            return commands;
        }
        commands.push(
            self.problem()
                .unwrap_or_else(|| cmd::status(&said("Templates saved · OK"), "ok")),
        );
        commands.extend(self.save());
        commands
    }

    fn edit(&mut self, text: String) -> Vec<Cmd> {
        let (service, section) = self.scope();
        self.library
            .entry(service.clone())
            .or_default()
            .insert(section.clone(), text);
        self.edited.insert((service, section));
        let mut commands = self.save();
        commands.push(self.contribution());
        commands.extend(self.problem());
        commands
    }

    /// The first error of the selected section, as the status.
    fn problem(&self) -> Option<Cmd> {
        let (_, errors) = templates::parse_partial(&self.shown());
        let error = errors.into_iter().next()?;
        Some(cmd::status(&said(&format!("ERROR: {error}")), "error"))
    }

    /// The status a section shows when nothing happened yet: its error, or the hint.
    fn idle(&self) -> Cmd {
        self.problem().unwrap_or_else(|| cmd::status(HINT, "idle"))
    }
}

impl Module for Templates {
    type Msg = Msg;

    fn subscriptions(&self) -> Subscriptions {
        Subscriptions {
            document: true,
            workspace: true,
            ..Default::default()
        }
    }

    fn update(&mut self, event: Event<Msg>) -> Vec<Cmd> {
        match event {
            Event::Init { .. } | Event::Workspace => vec![
                cmd::document_read(DOCUMENT),
                cmd::sources_read(SOURCES, FILE),
            ],
            Event::Shown => vec![cmd::document_read(DOCUMENT), self.idle()],
            Event::Document(check) if check.service != self.service => {
                vec![cmd::document_read(DOCUMENT)]
            }
            Event::Reply { tag, result } => match (tag.as_str(), result) {
                (DOCUMENT, Ok(document)) => {
                    self.service = document["service"].as_str().unwrap_or_default().to_owned();
                    self.sections = document["sections"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                    Vec::new()
                }
                (SOURCES, Ok(files)) => {
                    self.reread(&files);
                    vec![self.contribution()]
                }
                (LOCK, Ok(_)) => vec![cmd::sources_read(FRESH, FILE)],
                (FRESH, Ok(files)) => self.write(&files),
                (SAVE, Ok(_)) => self.saved_file(None),
                (LOCK, Err(failure)) => {
                    self.saving = false;
                    vec![cmd::status(
                        &said(&format!("ERROR: {}", failure.message)),
                        "error",
                    )]
                }
                (FRESH | SAVE, Err(failure)) => self.saved_file(Some(failure.message)),
                (_, Err(failure)) => {
                    vec![cmd::status(
                        &said(&format!("ERROR: {}", failure.message)),
                        "error",
                    )]
                }
                _ => Vec::new(),
            },
            Event::Ui {
                msg: Msg::Section(_),
                value: Some(tab),
            } => {
                let section = tab.trim_start_matches(TAB).to_owned();
                self.selected.insert(self.service.clone(), section);
                vec![self.idle()]
            }
            Event::Ui {
                msg: Msg::Edit,
                value: Some(text),
            } if text != self.shown() => self.edit(text),
            _ => Vec::new(),
        }
    }

    fn view(&self) -> Option<ui::Node> {
        let section = self.section();
        let (service, scope) = self.scope();
        let body = vec![
            ui::editor(format!("{service}/{scope}"), self.shown(), &Msg::Edit)
                .key("templates-editor")
                .label(format!("Templates · {}", title(&section)))
                .debounce(500),
        ];
        let tabs = self
            .tabs()
            .iter()
            .map(|name| {
                let body = if *name == section {
                    body.clone()
                } else {
                    Vec::new()
                };
                ui::tab(format!("{TAB}{name}"), title(name), body)
            })
            .collect();
        let tabs = ui::tabs(
            tabs,
            format!("{TAB}{section}"),
            &Msg::Section(String::new()),
        )
        .key("templates-sections");
        Some(ui::tabbed_panel(tabs, Vec::new(), Vec::new()))
    }
}

services_sdk::export!(Templates);
