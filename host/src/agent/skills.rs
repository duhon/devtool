//! The skills of every Agent turn. Installed modules' skills are Copilot skills; the
//! skills of the applied sources are served by the `source_skill` tool, so any number of
//! them fits the prompt (Copilot cuts skills beyond its 15,000-character skill budget).
//! The root `services-console` skill is compiled in and served by the `console_skill`
//! tool, so nothing here can replace it.
use crate::core::{skills, sources};
use crate::{Error, Result};
use serde_json::{Value, json};
use services_contracts::package::SKILLS_DIR;
use std::path::{Path, PathBuf};

/// The most characters of one `source_skill` reply page; Copilot hides a reply over
/// about 20 KB behind a file path.
const PAGE: usize = 12_000;

fn data(root: &Path) -> &Path {
    root.parent().unwrap_or(root)
}

/// `(module folder, skills folder)` of the installed modules that have skills.
fn module_dirs(data: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(data.join("modules")) else {
        return Vec::new();
    };
    let mut dirs: Vec<(String, PathBuf)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let dir = entry.path().join(SKILLS_DIR);
            (!name.starts_with('.') && dir.is_dir()).then_some((name, dir))
        })
        .collect();
    dirs.sort();
    dirs
}

/// The Copilot skills folders for the next turn: those of the installed modules.
pub(super) fn directories(root: &Path) -> Vec<PathBuf> {
    module_dirs(data(root))
        .into_iter()
        .map(|(_, dir)| dir)
        .collect()
}

struct SourceSkill {
    name: String,
    description: String,
    source: String,
    text: String,
}

/// The loadable skills of the applied sources, by name; a name found twice is listed once.
fn source_skills(root: &Path) -> Vec<SourceSkill> {
    let mut found: Vec<SourceSkill> = Vec::new();
    for (source, dir) in sources::skill_dirs(data(root)) {
        for folder in folders(&dir) {
            let Ok(text) = std::fs::read_to_string(folder.join(skills::FILE)) else {
                continue;
            };
            let Ok((name, description)) = skills::frontmatter(&text) else {
                continue;
            };
            if found.iter().all(|skill| skill.name != name) {
                found.push(SourceSkill {
                    name,
                    description,
                    source: source.clone(),
                    text,
                });
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// The names of the applied sources' skills, for the `source_skill` tool description.
pub(super) fn source_names(root: &Path) -> Vec<String> {
    source_skills(root)
        .into_iter()
        .map(|skill| skill.name)
        .collect()
}

/// The `source_skill` tool: without `name` a page of the skills with their descriptions,
/// with `name` a page of that skill's `SKILL.md`.
pub(super) fn source_skill(root: &Path, arguments: &Value) -> Result<Value> {
    let arguments = arguments
        .as_object()
        .ok_or_else(|| Error::new("source_skill arguments must be an object"))?;
    let offset = match arguments.get("offset") {
        None => 0,
        Some(value) => value
            .as_u64()
            .ok_or_else(|| Error::new("offset must be a non-negative integer"))?
            as usize,
    };
    let all = source_skills(root);
    let Some(name) = arguments.get("name") else {
        let mut size = 0;
        let mut page = Vec::new();
        for skill in all.iter().skip(offset) {
            size += skill.name.len() + skill.description.len() + skill.source.len() + 48;
            if size > PAGE && !page.is_empty() {
                break;
            }
            page.push(
                json!({"name":skill.name,"description":skill.description,"source":skill.source}),
            );
        }
        let next = offset + page.len();
        return Ok(json!({
            "skills": page,
            "total": all.len(),
            "nextOffset": (next < all.len()).then_some(next),
        }));
    };
    let name = name
        .as_str()
        .ok_or_else(|| Error::new("name must be a string"))?;
    let skill = all.iter().find(|skill| skill.name == name).ok_or_else(|| {
        Error::new(format!(
            "No source skill '{name}'. Call source_skill without name for the list."
        ))
    })?;
    let chars = skill.text.chars().count();
    let content: String = skill.text.chars().skip(offset).take(PAGE).collect();
    let next = offset + content.chars().count();
    Ok(json!({
        "name": skill.name,
        "source": skill.source,
        "content": content,
        "offset": offset,
        "totalChars": chars,
        "nextOffset": (next < chars).then_some(next),
    }))
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .filter(|path| {
            !path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .starts_with('.')
        })
        .collect();
    folders.sort();
    folders
}

/// Why skills in the folders of the next turn won't load: `<origin>: <skill>: <problem>`.
pub(super) fn problems(root: &Path) -> Vec<String> {
    let data = data(root);
    let origins = module_dirs(data)
        .into_iter()
        .map(|(module, dir)| (format!("module {module}"), dir))
        .chain(
            sources::skill_dirs(data)
                .into_iter()
                .map(|(source, dir)| (format!("source {source}"), dir)),
        );
    let mut problems = Vec::new();
    for (origin, dir) in origins {
        for folder in folders(&dir) {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            if let Err(problem) = std::fs::read_to_string(folder.join(skills::FILE))
                .map_err(|e| format!("cannot read {}: {e}", skills::FILE))
                .and_then(|text| skills::frontmatter(&text).map(drop))
            {
                problems.push(format!("{origin}: {name}: {problem}"));
            }
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn skill(folder: &Path, name: &str, description: &str) {
        std::fs::create_dir_all(folder.join(name)).unwrap();
        std::fs::write(
            folder.join(name).join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {description}\n---\nBody.\n"),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn modules_and_applied_sources_supply_the_skills() {
        let data = tempfile::tempdir().unwrap();
        let root = data.path().join(".agent");
        skill(
            &data.path().join("modules/rest/skills"),
            "module-rest",
            "REST",
        );
        skill(
            &data.path().join("modules/.removed-1/skills"),
            "module-old",
            "Old",
        );
        let broken = data.path().join("modules/grpc/skills/module-grpc");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("SKILL.md"), "---\nname: module-grpc\n---\n").unwrap();
        let team = tempfile::tempdir().unwrap();
        skill(&team.path().join("skills"), "deploy", "Deploys");
        let sources = sources::Sources::new(data.path());
        sources
            .save(&json!({"sources": [{"name": "Team", "kind": "folder", "path": team.path()}]}))
            .unwrap();
        sources.apply("team").await.unwrap();

        assert_eq!(
            directories(&root),
            [
                data.path().join("modules/grpc/skills"),
                data.path().join("modules/rest/skills"),
            ]
        );
        assert_eq!(source_names(&root), ["team-deploy"]);
        assert_eq!(
            problems(&root),
            ["module grpc: module-grpc: SKILL.md frontmatter has no description"]
        );
    }

    #[tokio::test]
    async fn source_skills_are_listed_and_read_in_pages() {
        let data = tempfile::tempdir().unwrap();
        let root = data.path().join(".agent");
        let team = tempfile::tempdir().unwrap();
        let long = "d".repeat(1000);
        for index in 0..30 {
            skill(&team.path().join("skills"), &format!("s{index:02}"), &long);
        }
        let body = format!(
            "---\nname: big\ndescription: Big\n---\n{}",
            "é".repeat(PAGE + 5)
        );
        std::fs::create_dir_all(team.path().join("skills/big")).unwrap();
        std::fs::write(team.path().join("skills/big/SKILL.md"), &body).unwrap();
        let sources = sources::Sources::new(data.path());
        sources
            .save(&json!({"sources": [{"name": "Team", "kind": "folder", "path": team.path()}]}))
            .unwrap();
        sources.apply("team").await.unwrap();

        let mut names = Vec::new();
        let mut offset = json!(0);
        while !offset.is_null() {
            let page = source_skill(&root, &json!({"offset": offset})).unwrap();
            assert!(page.to_string().len() <= 16 * 1024);
            assert_eq!(page["total"], 31);
            for skill in page["skills"].as_array().unwrap() {
                assert_eq!(skill["source"], "Team");
                names.push(skill["name"].as_str().unwrap().to_owned());
            }
            offset = page["nextOffset"].clone();
        }
        assert_eq!(names.len(), 31);
        assert_eq!(names[0], "team-big");

        let first = source_skill(&root, &json!({"name": "team-big"})).unwrap();
        assert_eq!(first["nextOffset"], PAGE);
        let rest = source_skill(&root, &json!({"name": "team-big", "offset": PAGE})).unwrap();
        assert!(rest["nextOffset"].is_null());
        let read = format!(
            "{}{}",
            first["content"].as_str().unwrap(),
            rest["content"].as_str().unwrap()
        );
        assert_eq!(
            read,
            std::fs::read_to_string(data.path().join("sources/team/skills/team-big/SKILL.md"))
                .unwrap()
        );
        assert!(source_skill(&root, &json!({"name": "unknown"})).is_err());
        assert!(source_skill(&root, &json!({"name": 1})).is_err());
    }
}
