use crate::i18n::choose;
use rhai::{AST, Engine, Map, Scope};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub api: u32,
    pub id: String,
    pub version: String,
    pub name: String,
    pub en: String,
    pub description: String,
    pub hint: String,
    pub script: String,
}
pub const BUNDLED: &str = include_str!("../../plugins/catalog.json");
pub const LIMIT: usize = 256 * 1024;
pub fn engine() -> Engine {
    let mut e = Engine::new();
    e.set_max_operations(3000)
        .set_max_expr_depths(24)
        .set_max_string_size(2048)
        .set_max_map_size(16)
        .set_max_array_size(32)
        .set_max_variables(16);
    for word in ["eval", "print", "debug", "while", "loop", "for", "do"] {
        e.disable_symbol(word);
    }
    e
}
pub fn catalog(s: &str, e: &Engine) -> Result<Vec<Package>, String> {
    let list: Vec<Package> = serde_json::from_str(s).map_err(|x| x.to_string())?;
    let mut ids = HashSet::new();
    if list.len() > 32 || s.len() > LIMIT {
        return Err("Catalog too large".into());
    }
    for p in &list {
        if !ids.insert(&p.id) {
            return Err("Duplicate plugin".into());
        }
        p.compile(e)?;
    }
    Ok(list)
}
impl Package {
    pub fn title(&self) -> &str {
        choose(&self.name, &self.en)
    }
    pub fn slot(&self) -> i32 {
        match self.id.as_str() {
            "monitor" => -1,
            "todo" => -2,
            "clipboard" => -3,
            _ => {
                let hash = self
                    .id
                    .bytes()
                    .fold(2166136261u32, |v, b| (v ^ b as u32).wrapping_mul(16777619));
                -100 - (hash & 0x3fffffff) as i32
            }
        }
    }
    pub fn newer(&self, old: &Self) -> bool {
        self.id == old.id
            && matches!((Version::parse(&self.version),Version::parse(&old.version)),(Ok(a),Ok(b)) if a.cmp_precedence(&b).is_gt())
    }
    pub fn compile(&self, e: &Engine) -> Result<AST, String> {
        if self.api != 1
            || self.id == "boom-taskbar"
            || self.id.is_empty()
            || self.id.len() > 48
            || !self
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
            || self.version.len() > 24
            || Version::parse(&self.version).is_err()
            || self.script.len() > 8192
            || [&self.name, &self.en, &self.description, &self.hint]
                .iter()
                .any(|v| v.trim().is_empty() || v.len() > 180 || v.chars().any(char::is_control))
        {
            return Err(choose(
                "插件格式或接口版本不兼容",
                "Invalid package or incompatible API",
            )
            .into());
        }
        let ast = e
            .compile_expression(&self.script)
            .map_err(|x| x.to_string())?;
        let output = run(e, &ast, &Input::default())?;
        let valid = match self.slot() {
            -1 => matches!(
                output.get("warning").and_then(|d| d.as_int().ok()),
                Some(1..=100)
            ),
            -2 => minutes(&output).is_some(),
            -3 => matches!(
                output.get("limit").and_then(|d| d.as_int().ok()),
                Some(1..=100)
            ),
            _ => output.get("value").is_some_and(|v| v.is_string()),
        };
        if !valid {
            return Err(choose("插件输出无效", "Invalid plugin output").into());
        }
        Ok(ast)
    }
}
pub fn minutes(m: &Map) -> Option<Vec<i32>> {
    let list = m.get("minutes")?.clone().try_cast::<rhai::Array>()?;
    if list.len() != 4 {
        return None;
    }
    list.iter()
        .map(|n| {
            n.as_int()
                .ok()
                .filter(|v| (1..=10080).contains(v))
                .map(|v| v as i32)
        })
        .collect()
}
#[derive(Default)]
pub struct Input {
    pub cpu: i64,
    pub ram: i64,
    pub clicks: i64,
    pub time: String,
    pub date: String,
}
pub fn run(e: &Engine, ast: &AST, i: &Input) -> Result<Map, String> {
    let mut scope = Scope::new();
    scope
        .push_constant("english", crate::i18n::en())
        .push_constant("cpu", i.cpu)
        .push_constant("ram", i.ram)
        .push_constant("clicks", i.clicks)
        .push_constant("time", i.time.clone())
        .push_constant("date", i.date.clone());
    e.eval_ast_with_scope(&mut scope, ast)
        .map_err(|x| x.to_string())
}
