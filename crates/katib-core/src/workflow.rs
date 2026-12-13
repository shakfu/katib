//! Workflows (docs/dev/workflows.md): a template note, the run folder made from it, and the
//! steps of a run still to do. No agent here: the caller runs each step and hands back its text.
//!
//! A step is a level-two section whose whole content is one HTML comment, the instruction. A
//! run's README says it is a run with a `run:` mapping, which holds the plan (order, pages,
//! models), so a run resumes without its template.
//!
//! A template with `pages:` fans out: the links of one step's section (the outline) name the
//! pages, and another step's instruction is run once per page.

use std::fmt;
use std::ops::{Range, RangeInclusive};

use yaml_rust2::{Yaml, YamlLoader};

use crate::md::{self, Kind};
use crate::{Entry, Vault, VaultError};
use crate::{front, paths};

#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<VaultError> for Error {
    fn from(e: VaultError) -> Self {
        Self(e.to_string())
    }
}

fn key(name: &str) -> Yaml {
    Yaml::String(name.into())
}

fn error(message: impl Into<String>) -> Error {
    Error(message.into())
}

/// The kind of model a step needs. Each machine maps a role to a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Planning and synthesis.
    Strong,
    /// Work done many times, such as one page each.
    Fast,
}

impl Role {
    pub const ALL: [Role; 2] = [Role::Strong, Role::Fast];

    pub fn name(self) -> &'static str {
        match self {
            Self::Strong => "strong",
            Self::Fast => "fast",
        }
    }

    fn parse(value: &Yaml, key: &str) -> Result<Self, Error> {
        match value.as_str() {
            Some("strong") => Ok(Self::Strong),
            Some("fast") => Ok(Self::Fast),
            _ => Err(error(format!("`{key}` must be `strong` or `fast`"))),
        }
    }
}

/// The model a kind of step runs on: a role, which each machine maps to a model, or a model
/// id. A template names roles, so it runs on any provider; a run may name ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Model {
    Role(Role),
    Id(String),
}

impl Model {
    /// The role's name or the id.
    pub fn name(&self) -> &str {
        match self {
            Self::Role(role) => role.name(),
            Self::Id(id) => id,
        }
    }

    /// `strong` or `fast` as a role, any other text as a model id.
    pub fn named(text: &str) -> Self {
        match text.trim() {
            "strong" => Self::Role(Role::Strong),
            "fast" => Self::Role(Role::Fast),
            id => Self::Id(id.to_owned()),
        }
    }

    /// A role, or, where `ids` allows, a model id.
    fn parse(value: &Yaml, key: &str, ids: bool) -> Result<Self, Error> {
        match value.as_str().map(str::trim) {
            Some(text) if ids && !text.is_empty() && Role::parse(value, key).is_err() => {
                Ok(Self::Id(text.to_owned()))
            }
            _ => Role::parse(value, key)
                .map(Self::Role)
                .map_err(|e| match ids {
                    true => error(format!("`{key}` must be `strong`, `fast` or a model id")),
                    false => e,
                }),
        }
    }
}

/// The bounds of `pages.max`, `pages.words` and `pages.turns`.
pub const MAX_PAGES: RangeInclusive<usize> = 1..=50;
pub const WORDS: RangeInclusive<u32> = 50..=20_000;
pub const TURNS: RangeInclusive<u32> = 1..=200;
/// The bounds of `budget`, in USD.
pub const BUDGET: RangeInclusive<f64> = 0.01..=10_000.0;

/// `pages:`: one page per link in the outline step, each written by its own agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pages {
    /// The step whose links name the pages.
    pub from: String,
    /// The step whose instruction is run once per page.
    pub step: String,
    /// Pages past this many are dropped.
    pub max: usize,
    /// A page's target length, `<% words %>` in the instruction.
    pub words: u32,
    /// The most model calls one page's agent makes.
    pub turns: u32,
}

/// How a run goes: its step order, its pages, and the role each kind of step runs on.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub order: Vec<String>,
    pub pages: Option<Pages>,
    /// The model of every step but the pages.
    pub steps: Model,
    /// The model of each page's agent.
    pub page_model: Model,
    /// The most the run may spend, in USD.
    pub budget: Option<f64>,
}

/// A run's `run:` mapping, as the runner needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct RunState {
    pub plan: Plan,
    /// What the run has spent so far, in USD.
    pub spent: f64,
}

/// One run's changes to its template's folder and plan: what the run dialog and
/// `run_workflow` set. `None` keeps the template's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// A folder pattern, as `workflow.folder` takes.
    pub folder: Option<String>,
    pub max: Option<usize>,
    pub words: Option<u32>,
    pub turns: Option<u32>,
    pub steps: Option<Model>,
    pub pages: Option<Model>,
    pub budget: Option<f64>,
}

/// A key of a template's `params:`: what a run asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub name: String,
    /// The value a run takes when given none; `None` (`~`) makes the input required.
    pub default: Option<String>,
}

/// A template's `workflow:` mapping, checked against its sections.
#[derive(Clone, Debug, PartialEq)]
pub struct Template {
    /// The keys of `params:`, in order.
    pub inputs: Vec<Input>,
    /// `folder`, with `<% name %>` placeholders; `None` for the default.
    pub folder: Option<String>,
    pub plan: Plan,
}

/// A step still to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub name: String,
    pub instruction: String,
    /// Set for the step run once per page.
    pub pages: Option<Pages>,
}

/// A page an outline names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// Its note id, in the run folder.
    pub id: String,
    pub title: String,
    /// The outline's words after the link: what the page covers.
    pub scope: String,
}

/// A level-two section: its name, and its instruction if it is a step.
struct Section {
    name: String,
    /// Its content: from after the heading to the next section.
    range: Range<usize>,
    instruction: Option<Instruction>,
}

/// A step's `::: {.content-hidden}` div, first in its section. Rendering leaves it out; the
/// step's output goes below it, so a run keeps its instructions.
struct Instruction {
    /// The text between the div's fences.
    text: String,
    /// Where the div ends: the output goes after it.
    end: usize,
    /// Nothing but blank lines follows the div: the step is still to do.
    pending: bool,
}

impl Section {
    fn pending(&self) -> Option<&Instruction> {
        self.instruction.as_ref().filter(|i| i.pending)
    }
}

/// The template `source` describes, or `None` if it has no `workflow:` mapping.
pub fn template(source: &str) -> Result<Option<Template>, Error> {
    let Some(root) = front_matter(source)? else {
        return Ok(None);
    };
    let Some(workflow) = root.get(&key("workflow")) else {
        return Ok(None);
    };
    let Yaml::Hash(workflow) = workflow else {
        return Err(error("`workflow:` must be a mapping"));
    };
    let folder = match workflow.get(&key("folder")) {
        None => None,
        Some(value) => match value.as_str() {
            Some(v) if !v.trim().is_empty() => Some(v.trim().to_owned()),
            _ => return Err(error("`workflow.folder` must be a path")),
        },
    };
    let plan = plan(source, workflow, "workflow", &["folder"])?;
    if let Some(pages) = &plan.pages {
        let pending = sections(source)
            .into_iter()
            .any(|s| s.name == pages.step && s.pending().is_some());
        if !pending {
            return Err(error(format!(
                "`workflow.pages.step` names `{}`, which needs an instruction",
                pages.step
            )));
        }
    }
    let inputs = match root.get(&key("params")) {
        None => Vec::new(),
        Some(Yaml::Hash(params)) => params
            .iter()
            .map(|(k, v)| {
                let name = k
                    .as_str()
                    .ok_or_else(|| error("a `params` key must be a name"))?
                    .to_owned();
                let default = match v {
                    Yaml::Null => None,
                    Yaml::String(s) => Some(s.clone()),
                    Yaml::Integer(n) => Some(n.to_string()),
                    Yaml::Real(r) => Some(r.clone()),
                    Yaml::Boolean(b) => Some(b.to_string()),
                    _ => return Err(error(format!("`params.{name}` must be one value or `~`"))),
                };
                Ok(Input { name, default })
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(error("`params:` must be a mapping")),
    };
    Ok(Some(Template {
        inputs,
        folder,
        plan,
    }))
}

/// The plan in mapping `map` (`workflow:` or `run:`), checked against `source`'s sections.
/// Keys other than `order`, `pages`, `models` and `extra` are refused.
fn plan(
    source: &str,
    map: &yaml_rust2::yaml::Hash,
    at: &str,
    extra: &[&str],
) -> Result<Plan, Error> {
    let mut order = None;
    let mut pages = None;
    let mut budget = None;
    let (mut steps, mut page_model) = (Model::Role(Role::Strong), Model::Role(Role::Fast));
    // A run's models may be ids; a template's are roles, so it runs on any provider.
    let ids = at == "run";
    for (k, value) in map {
        match k.as_str() {
            Some("order") => order = Some(names(value, &format!("{at}.order"))?),
            Some("pages") => pages = Some(parse_pages(value, &format!("{at}.pages"))?),
            Some("budget") => {
                let usd = value.as_f64().or_else(|| value.as_i64().map(|n| n as f64));
                budget = Some(dollars(usd.unwrap_or(f64::NAN), &format!("{at}.budget"))?);
            }
            Some("models") => {
                let Yaml::Hash(models) = value else {
                    return Err(error(format!("`{at}.models` must be a mapping")));
                };
                for (k, v) in models {
                    match k.as_str() {
                        Some("steps") => {
                            steps = Model::parse(v, &format!("{at}.models.steps"), ids)?
                        }
                        Some("pages") => {
                            page_model = Model::parse(v, &format!("{at}.models.pages"), ids)?
                        }
                        other => {
                            return Err(error(format!(
                                "unknown key `{at}.models.{}`; expected `steps` or `pages`",
                                other.unwrap_or("?")
                            )));
                        }
                    }
                }
            }
            Some(k) if extra.contains(&k) => {}
            other => {
                return Err(error(format!(
                    "unknown key `{at}.{}`; expected one of {}",
                    other.unwrap_or("?"),
                    ["order", "pages", "models", "budget"]
                        .iter()
                        .chain(extra)
                        .map(|k| format!("`{k}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
    }
    let order = check_order(source, order)?;
    if let Some(p) = &pages {
        let at_step = |name: &str| order.iter().position(|n| n == name);
        match (at_step(&p.from), at_step(&p.step)) {
            (Some(from), Some(step)) if from < step => {}
            (Some(_), Some(_)) => {
                return Err(error(format!(
                    "`{at}.pages`: `{}` must run before `{}`",
                    p.from, p.step
                )));
            }
            _ => {
                return Err(error(format!(
                    "`{at}.pages`: `{}` and `{}` must both be steps",
                    p.from, p.step
                )));
            }
        }
    }
    Ok(Plan {
        order,
        pages,
        steps,
        page_model,
        budget,
    })
}

/// `usd`, if `BUDGET` holds it.
fn dollars(usd: f64, key: &str) -> Result<f64, Error> {
    match BUDGET.contains(&usd) {
        true => Ok(usd),
        false => Err(error(format!(
            "`{key}` must be a number of dollars from {} to {}",
            BUDGET.start(),
            BUDGET.end()
        ))),
    }
}

fn parse_pages(value: &Yaml, at: &str) -> Result<Pages, Error> {
    let Yaml::Hash(map) = value else {
        return Err(error(format!("`{at}` must be a mapping")));
    };
    let mut pages = Pages {
        from: String::new(),
        step: "Pages".into(),
        max: 8,
        words: 1000,
        turns: 30,
    };
    let number = |v: &Yaml, k: &str, range: RangeInclusive<i64>| match v.as_i64() {
        Some(n) => within(n, range, &format!("{at}.{k}")),
        None => within(i64::MIN, range, &format!("{at}.{k}")),
    };
    let wide = |r: &RangeInclusive<u32>| i64::from(*r.start())..=i64::from(*r.end());
    for (k, v) in map {
        match k.as_str() {
            Some("from") => pages.from = v.as_str().unwrap_or_default().trim().to_owned(),
            Some("step") => pages.step = v.as_str().unwrap_or_default().trim().to_owned(),
            Some("max") => {
                let range = *MAX_PAGES.start() as i64..=*MAX_PAGES.end() as i64;
                pages.max = number(v, "max", range)? as usize
            }
            Some("words") => pages.words = number(v, "words", wide(&WORDS))? as u32,
            Some("turns") => pages.turns = number(v, "turns", wide(&TURNS))? as u32,
            other => {
                return Err(error(format!(
                    "unknown key `{at}.{}`; expected `from`, `step`, `max`, `words` or `turns`",
                    other.unwrap_or("?")
                )));
            }
        }
    }
    if pages.from.is_empty() || pages.step.is_empty() {
        return Err(error(format!("`{at}.from` must name the outline step")));
    }
    Ok(pages)
}

/// `n`, if `range` holds it.
fn within(n: i64, range: RangeInclusive<i64>, key: &str) -> Result<i64, Error> {
    match range.contains(&n) {
        true => Ok(n),
        false => Err(error(format!(
            "`{key}` must be a whole number from {} to {}",
            range.start(),
            range.end()
        ))),
    }
}

/// `plan` as a YAML flow mapping, for a run's front matter.
fn plan_yaml(plan: &Plan) -> String {
    let mut out = format!("order: {}", front::list(&plan.order));
    if let Some(p) = &plan.pages {
        out += &format!(
            ", pages: {{from: {}, step: {}, max: {}, words: {}, turns: {}}}",
            front::scalar(&p.from),
            front::scalar(&p.step),
            p.max,
            p.words,
            p.turns
        );
    }
    out += &format!(
        ", models: {{steps: {}, pages: {}}}",
        front::scalar(plan.steps.name()),
        front::scalar(plan.page_model.name())
    );
    if let Some(usd) = plan.budget {
        out += &format!(", budget: {usd}");
    }
    out
}

/// The steps of the run `source` still to do, in run order, or `None` if it is not a run.
pub fn pending(source: &str) -> Result<Option<Vec<Step>>, Error> {
    let Some((_, _, RunState { plan, .. })) = run(source)? else {
        return Ok(None);
    };
    let sections = sections(source);
    Ok(Some(
        plan.order
            .iter()
            .filter_map(|name| {
                let s = sections.iter().find(|s| s.name == *name)?;
                let instruction = s.pending()?;
                let pages = plan.pages.clone().filter(|p| p.step == *name);
                Some(Step {
                    name: name.clone(),
                    instruction: instruction.text.clone(),
                    pages,
                })
            })
            .collect(),
    ))
}

/// A few markdown lines on the template or run `source`, for live mode, which hides front
/// matter: its inputs, steps, pages, models and budget. A fault in the front matter is shown
/// in their place. `None` for a note that is neither.
pub fn summary(source: &str) -> Option<String> {
    let models = |plan: &Plan| {
        let pages = plan
            .pages
            .as_ref()
            .map(|_| format!(", {} for pages", plan.page_model.name()));
        format!(
            "- Models: {} for steps{}",
            plan.steps.name(),
            pages.unwrap_or_default()
        )
    };
    let pages = |plan: &Plan| {
        plan.pages.as_ref().map(|p| {
            format!(
                "- Pages: up to {} from {}, about {} words and {} turns each",
                p.max, p.from, p.words, p.turns
            )
        })
    };
    let mut lines = Vec::new();
    match template(source) {
        Err(e) => return Some(format!("**Workflow template**: {e}")),
        Ok(Some(t)) => {
            lines.push("**Workflow template**".to_owned());
            if !t.inputs.is_empty() {
                let inputs: Vec<String> = t
                    .inputs
                    .iter()
                    .map(|i| match &i.default {
                        Some(d) => format!("{} = {d}", i.name),
                        None => format!("{} (required)", i.name),
                    })
                    .collect();
                lines.push(format!("- Inputs: {}", inputs.join("; ")));
            }
            lines.push(format!("- Steps: {}", t.plan.order.join(", ")));
            lines.extend(pages(&t.plan));
            lines.push(models(&t.plan));
            if let Some(usd) = t.plan.budget {
                lines.push(format!("- Budget: ${usd}"));
            }
        }
        Ok(None) => {
            let state = match run(source) {
                Err(e) => return Some(format!("**Workflow run**: {e}")),
                Ok(None) => return None,
                Ok(Some((_, _, state))) => state,
            };
            let left: Vec<String> = pending(source)
                .ok()
                .flatten()
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.name)
                .collect();
            lines.push("**Workflow run**".to_owned());
            let steps: Vec<String> = state
                .plan
                .order
                .iter()
                .map(|name| match left.contains(name) {
                    true => format!("{name} (to do)"),
                    false => name.clone(),
                })
                .collect();
            lines.push(format!("- Steps: {}", steps.join(", ")));
            lines.extend(pages(&state.plan));
            lines.push(models(&state.plan));
            match (state.plan.budget, state.spent > 0.0) {
                (Some(usd), _) => lines.push(format!("- Spent: ${:.2} of ${usd}", state.spent)),
                (None, true) => lines.push(format!("- Spent: ${:.2}", state.spent)),
                (None, false) => {}
            }
        }
    }
    Some(lines.join("\n"))
}

/// The plan and spend of the run `source`, or `None` if it is not a run.
pub fn run_state(source: &str) -> Result<Option<RunState>, Error> {
    Ok(run(source)?.map(|(_, _, state)| state))
}

/// `source`, a run, with its models set to ids: what each kind of step ran on.
pub fn with_models(source: &str, steps: &str, pages: &str) -> Result<String, Error> {
    rewrite_run(source, |state| {
        state.plan.steps = Model::Id(steps.to_owned());
        state.plan.page_model = Model::Id(pages.to_owned());
    })
}

/// `source`, a run, with `usd` as what it has spent.
pub fn with_spent(source: &str, usd: f64) -> Result<String, Error> {
    rewrite_run(source, |state| state.spent = usd)
}

fn rewrite_run(source: &str, change: impl FnOnce(&mut RunState)) -> Result<String, Error> {
    let Some((template, date, mut state)) = run(source)? else {
        return Err(error("not a workflow run"));
    };
    change(&mut state);
    Ok(front::set(
        source,
        "run",
        Some(&run_yaml(&template, &date, &state.plan, state.spent)),
    ))
}

/// The `run:` mapping of `source`: its template, date, plan and spend.
fn run(source: &str) -> Result<Option<(String, String, RunState)>, Error> {
    let Some(root) = front_matter(source)? else {
        return Ok(None);
    };
    let Some(run) = root.get(&key("run")) else {
        return Ok(None);
    };
    let Yaml::Hash(run) = run else {
        return Err(error("`run:` must be a mapping"));
    };
    let plan = plan(source, run, "run", &["template", "date", "spent"])?;
    let spent = match run.get(&key("spent")) {
        None => 0.0,
        Some(v) => match v.as_f64().or_else(|| v.as_i64().map(|n| n as f64)) {
            Some(usd) if usd >= 0.0 => usd,
            _ => return Err(error("`run.spent` must be a number of dollars")),
        },
    };
    let text = |k: &str| {
        run.get(&key(k))
            .and_then(|v| {
                v.as_str()
                    .map(String::from)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .unwrap_or_default()
    };
    Ok(Some((
        text("template"),
        text("date"),
        RunState { plan, spent },
    )))
}

fn run_yaml(template: &str, date: &str, plan: &Plan, spent: f64) -> String {
    let spent = match spent > 0.0 {
        true => format!(", spent: {spent:.4}"),
        false => String::new(),
    };
    format!(
        "{{template: {}, date: {}, {}{spent}}}",
        front::scalar(template),
        front::scalar(date),
        plan_yaml(plan)
    )
}

/// The pages the outline step of a run names, as notes in run folder `folder`, with `source`
/// pointing each outline link at its page. A page is a wiki link in the outline whose target
/// has no folder, such as `[[tokio|Tokio]]`, or is in the run folder; another link with a
/// folder is a reference. Pages past
/// `pages.max` are dropped.
pub fn pages(source: &str, folder: &str, pages: &Pages) -> Result<(String, Vec<Page>), Error> {
    let sections = sections(source);
    let Some(outline) = sections.iter().find(|s| s.name == pages.from) else {
        return Err(error(format!("no section `{}`", pages.from)));
    };
    if outline.pending().is_some() {
        return Err(error(format!("the step `{}` is not done", pages.from)));
    }
    // The outline's output: after its instruction.
    let start = outline
        .instruction
        .as_ref()
        .map_or(outline.range.start, |i| i.end);
    let mut out = source.to_owned();
    let mut found: Vec<Page> = Vec::new();
    let mut edits = Vec::new();
    for link in crate::parse(source).links {
        let inside = start <= link.range.start && link.range.end <= outline.range.end;
        let target = link.target.trim().trim_end_matches(".md");
        // A link already pointed at the run folder names the same page.
        let name = target.strip_prefix(&format!("{folder}/")).unwrap_or(target);
        if !inside || link.kind != crate::LinkKind::Wiki || name.contains('/') {
            continue;
        }
        let id = format!("{folder}/{}", slug(name));
        let title = link
            .label
            .clone()
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| name.to_owned());
        let line_end = source[link.range.end..]
            .find('\n')
            .map_or(source.len(), |i| link.range.end + i);
        let scope = source[link.range.end..line_end]
            .trim()
            .trim_start_matches([':', '-', '\u{2013}', '\u{2014}'])
            .trim()
            .to_owned();
        if found.iter().all(|p| p.id != id) && found.len() < pages.max {
            found.push(Page {
                id: id.clone(),
                title: title.clone(),
                scope,
            });
        }
        // A page past `max` is not written, so its link would name no note: keep its title.
        let kept = found.iter().any(|p| p.id == id);
        edits.push((
            link.range.clone(),
            match kept {
                true => format!("[[{id}|{title}]]"),
                false => title,
            },
        ));
    }
    if found.is_empty() {
        return Err(error(format!(
            "the step `{}` names no pages: link each as [[name|Title]]",
            pages.from
        )));
    }
    for (range, link) in edits.into_iter().rev() {
        out.replace_range(range, &link);
    }
    Ok((out, found))
}

/// `source` with step `name`'s instruction replaced by `output`. Fails if the step is done.
pub fn fill(source: &str, name: &str, output: &str) -> Result<String, Error> {
    let sections = sections(source);
    let Some(section) = sections.iter().find(|s| s.name == name) else {
        return Err(error(format!("no section `{name}`")));
    };
    let Some(instruction) = section.pending() else {
        return Err(error(format!("section `{name}` is already filled")));
    };
    let output = output.trim();
    if output.is_empty() {
        return Err(error(format!("the step `{name}` produced no text")));
    }
    let after = &source[section.range.end..];
    let gap = if after.is_empty() { "\n" } else { "\n\n" };
    Ok(format!(
        "{}\n\n{output}{gap}{after}",
        &source[..instruction.end],
    ))
}

/// Creates a run of template `template_id`, whose text is `source`: a new folder holding
/// `README.md`, the template with `inputs` filled in, as its `params:` and in its text. An
/// input given no value takes its default. `date` is `YYYY-MM-DD`. Without a
/// `folder`, the run goes beside the template, named `<% yymmdd %>-<% first input %>`. Returns the
/// README's entry.
pub fn create(
    vault: &Vault,
    template_id: &str,
    source: &str,
    inputs: &[(String, String)],
    settings: &Settings,
    date: &str,
) -> Result<Entry, Error> {
    let Some(mut template) = template(source)? else {
        return Err(error(format!("{template_id} is not a workflow template")));
    };
    apply(&mut template, settings)?;
    // `YYMMDD`, for short folder names.
    let yymmdd: String = date.get(2..).unwrap_or(date).replace('-', "");
    let mut values: Vec<(&str, &str)> = vec![("date", date), ("yymmdd", &yymmdd)];
    // A page step's limits, so the outline's instruction can ask for `<% max %>` pages.
    let limits = template
        .plan
        .pages
        .as_ref()
        .map(|p| (p.max.to_string(), p.words.to_string()));
    if let Some((max, words)) = &limits {
        values.push(("max", max));
        values.push(("words", words));
    }
    for input in &template.inputs {
        let name = input.name.as_str();
        let value = inputs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
            .or(input.default.as_deref())
            .ok_or_else(|| error(format!("`{name}` needs a value")))?;
        values.push((name, value));
    }
    let pattern = folder_pattern(template_id, &template);
    let slugged: Vec<(&str, String)> = values.iter().map(|(k, v)| (*k, slug(v))).collect();
    let slugged: Vec<(&str, &str)> = slugged.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let folder = free_folder(vault, substitute(&pattern, &slugged).trim_matches('/'))?;

    let body_start = body_start(source);
    let body = substitute(&source[body_start..], &values);
    let mut text = format!(
        "{}Run of [[{template_id}]] on {date}.\n\n{}",
        &source[..body_start],
        body.trim_start_matches('\n')
    );
    if !template.inputs.is_empty() {
        let params: Vec<String> = template
            .inputs
            .iter()
            .map(|input| {
                let (_, value) = values
                    .iter()
                    .find(|(k, _)| *k == input.name)
                    .expect("checked");
                format!("{}: {}", front::scalar(&input.name), front::scalar(value))
            })
            .collect();
        text = front::set(&text, "params", Some(&format!("{{{}}}", params.join(", "))));
    }
    // A title such as `Research: <% topic %>` names the run.
    let title = front_matter(&text)?.and_then(|root| {
        root.get(&key("title"))
            .and_then(|t| t.as_str().map(String::from))
    });
    if let Some(title) = title.filter(|t| t.contains("<%")) {
        text = front::set(
            &text,
            "title",
            Some(&front::scalar(&substitute(&title, &values))),
        );
    }
    text = front::set(&text, "workflow", None);
    let run = run_yaml(template_id, date, &template.plan, 0.0);
    text = front::set(&text, "run", Some(&run));
    Ok(vault.create(&format!("{folder}/README"), &text)?)
}

/// The folder pattern a run of `template` goes in: its `folder`, else beside the template, in
/// its folder when it is a folder page.
pub fn folder_pattern(template_id: &str, template: &Template) -> String {
    template.folder.clone().unwrap_or_else(|| {
        let base = paths::page_folder(template_id).unwrap_or(template_id);
        match template.inputs.first() {
            Some(first) => format!("{base}/<% yymmdd %>-<% {} %>", first.name),
            None => format!("{base}/<% yymmdd %>"),
        }
    })
}

/// `template` with one run's `settings`, each checked as its template key is.
fn apply(template: &mut Template, settings: &Settings) -> Result<(), Error> {
    if let Some(folder) = settings.folder.as_deref().map(str::trim)
        && !folder.is_empty()
    {
        template.folder = Some(folder.to_owned());
    }
    let plan = &mut template.plan;
    if let Some(model) = &settings.steps {
        plan.steps = model.clone();
    }
    if let Some(model) = &settings.pages {
        plan.page_model = model.clone();
    }
    if let Some(usd) = settings.budget {
        plan.budget = Some(dollars(usd, "budget")?);
    }
    let sized = settings.max.is_some() || settings.words.is_some() || settings.turns.is_some();
    let Some(pages) = &mut plan.pages else {
        return match sized {
            true => Err(error("this workflow has no page step to size")),
            false => Ok(()),
        };
    };
    let wide = |r: &RangeInclusive<u32>| i64::from(*r.start())..=i64::from(*r.end());
    if let Some(max) = settings.max {
        let range = *MAX_PAGES.start() as i64..=*MAX_PAGES.end() as i64;
        pages.max = within(max as i64, range, "pages.max")? as usize;
    }
    if let Some(words) = settings.words {
        pages.words = within(i64::from(words), wide(&WORDS), "pages.words")? as u32;
    }
    if let Some(turns) = settings.turns {
        pages.turns = within(i64::from(turns), wide(&TURNS), "pages.turns")? as u32;
    }
    Ok(())
}

/// `folder`, or `folder-2`, `folder-3`, ... if it exists. Refuses a folder that is no valid path.
fn free_folder(vault: &Vault, folder: &str) -> Result<String, Error> {
    vault.entry(&format!("{folder}/README"))?;
    let free = (1..)
        .map(|n| match n {
            1 => folder.to_owned(),
            n => format!("{folder}-{n}"),
        })
        .find(|f| !vault.root().join(f).exists())
        .expect("some number is free");
    Ok(free)
}

/// The top-level mapping of `source`'s front matter, if it has a block.
fn front_matter(source: &str) -> Result<Option<yaml_rust2::yaml::Hash>, Error> {
    let start = body_start(source);
    if start == 0 {
        return Ok(None);
    }
    let block: Vec<&str> = source[..start]
        .lines()
        .filter(|l| !matches!(l.trim_end(), "---" | "..."))
        .collect();
    let docs = YamlLoader::load_from_str(&block.join("\n"))
        .map_err(|e| error(format!("front matter: {e}")))?;
    Ok(match docs.into_iter().next() {
        Some(Yaml::Hash(hash)) => Some(hash),
        _ => None,
    })
}

/// Where the body starts: after the front matter block and its line break, else 0.
fn body_start(source: &str) -> usize {
    match md::parse(source).first() {
        Some(node) if node.kind == Kind::FrontMatter => source[node.range.end..]
            .find('\n')
            .map_or(source.len(), |i| node.range.end + i + 1),
        _ => 0,
    }
}

/// A list of section names under `key`.
fn names(value: &Yaml, key: &str) -> Result<Vec<String>, Error> {
    let items = value
        .as_vec()
        .ok_or_else(|| error(format!("`{key}` must be a list of section names")))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(String::from)
                .ok_or_else(|| error(format!("`{key}` must be a list of section names")))
        })
        .collect()
}

/// `order`, checked against `source`'s sections; without one, the steps in document order.
fn check_order(source: &str, order: Option<Vec<String>>) -> Result<Vec<String>, Error> {
    let sections = sections(source);
    for (i, s) in sections.iter().enumerate() {
        if sections[..i].iter().any(|t| t.name == s.name) {
            return Err(error(format!("two sections are named `{}`", s.name)));
        }
    }
    let Some(order) = order else {
        return Ok(sections
            .iter()
            .filter(|s| s.instruction.is_some())
            .map(|s| s.name.clone())
            .collect());
    };
    for (i, name) in order.iter().enumerate() {
        if !sections.iter().any(|s| s.name == *name) {
            return Err(error(format!(
                "`order` names `{name}`, which is no section"
            )));
        }
        if order[..i].contains(name) {
            return Err(error(format!("`order` names `{name}` twice")));
        }
    }
    if let Some(s) = sections
        .iter()
        .find(|s| s.instruction.is_some() && !order.contains(&s.name))
    {
        return Err(error(format!(
            "section `{}` has an instruction but is not in `order`",
            s.name
        )));
    }
    Ok(order)
}

/// Every level-two section, in document order.
fn sections(source: &str) -> Vec<Section> {
    let nodes = md::parse(source);
    let hidden = md::hidden_divs(source);
    let heads: Vec<(usize, &md::Node)> = nodes
        .iter()
        // A heading inside an instruction is part of it.
        .filter(|n| !hidden.iter().any(|h| h.contains(&n.range.start)))
        .filter_map(|n| match n.kind {
            Kind::Heading(level) if level <= 2 => Some((level as usize, n)),
            _ => None,
        })
        .collect();
    heads
        .iter()
        .enumerate()
        .filter(|(_, (level, _))| *level == 2)
        .map(|(i, (_, head))| {
            let end = heads
                .get(i + 1)
                .map_or(source.len(), |(_, n)| n.range.start);
            let content = head.range.end..end;
            let text = &source[content.clone()];
            let first = content.start + (text.len() - text.trim_start().len());
            let div = hidden
                .iter()
                .find(|d| d.start == first && d.end <= content.end);
            Section {
                name: head.plain_text().trim().to_owned(),
                range: content.clone(),
                instruction: div.and_then(|d| instruction(source, d.clone(), content.end)),
            }
        })
        .collect()
}

/// The instruction in the hidden div at `div`, if it has text, in a section ending at
/// `section_end`.
fn instruction(source: &str, div: Range<usize>, section_end: usize) -> Option<Instruction> {
    let end = div.end;
    let div = &source[div];
    // Between the opening fence line and the closing one.
    let inner = div.split_once('\n')?.1.rsplit_once('\n')?.0.trim();
    if inner.is_empty() {
        return None;
    }
    Some(Instruction {
        text: inner.to_owned(),
        end,
        pending: source[end..section_end].trim().is_empty(),
    })
}

/// `text` with each `<% name %>` in `values` replaced, in one pass: a value is never read
/// again. A placeholder naming nothing in `values` stays. `<% name %>` over `{name}`: q2 reads
/// bare braces as attribute syntax and refuses the block, where `<% name %>` is plain text.
pub fn substitute(text: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find("<%") {
        out.push_str(&rest[..open]);
        let after = &rest[open + 2..];
        let value = after.find("%>").and_then(|close| {
            let key = after[..close].trim();
            let (_, v) = values.iter().find(|(k, _)| *k == key)?;
            Some((*v, close))
        });
        match value {
            Some((v, close)) => {
                out.push_str(v);
                rest = &after[close + 2..];
            }
            None => {
                out.push_str("<%");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// A path part from free text: lowercase letters and digits, other runs as one `-`, at most
/// 60 characters.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(60).collect();
    match out.trim_end_matches('-') {
        "" => "untitled".into(),
        s => s.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_dir::TempDir;

    const TEMPLATE: &str = "---\ntitle: \"Research: <% topic %>\"\nparams:\n  topic:\n  angle: broad\nworkflow:\n  folder: research/<% date %>-<% topic %>\n  \
        order: [Research Findings, Sources, Summary]\n---\n\n## Summary\n\n::: {.content-hidden}\nSummarize \
        \"Research Findings\".\n:::\n\n## Research Findings\n\n::: {.content-hidden}\nSearch for <% topic %>.\n:::\n\n\
        ## Sources\n\n::: {.content-hidden}\nList the sources.\n:::\n";

    #[test]
    fn a_template_has_null_inputs_and_a_checked_order() {
        let t = template(TEMPLATE).unwrap().unwrap();
        let input = |name: &str, default: Option<&str>| Input {
            name: name.into(),
            default: default.map(String::from),
        };
        assert_eq!(
            t.inputs,
            [input("topic", None), input("angle", Some("broad"))]
        );
        let typed = template("---\nparams: {n: 3, on: true, x: 1.5}\nworkflow: {}\n---\n").unwrap();
        let defaults: Vec<_> = typed
            .unwrap()
            .inputs
            .into_iter()
            .map(|i| i.default)
            .collect();
        assert_eq!(
            defaults,
            [Some("3".into()), Some("true".into()), Some("1.5".into())]
        );
        assert_eq!(t.folder.as_deref(), Some("research/<% date %>-<% topic %>"));
        assert_eq!(t.plan.order, ["Research Findings", "Sources", "Summary"]);
        assert_eq!(template("---\ntitle: x\n---\n# A\n").unwrap(), None);
        assert_eq!(template("# A\n").unwrap(), None);
    }

    #[test]
    fn without_order_steps_run_in_document_order() {
        let t =
            template("---\nworkflow: {}\n---\n## B\n::: {.content-hidden}\nb\n:::\n## A\n::: {.content-hidden}\na\n:::\n## C\ntext\n")
                .unwrap()
                .unwrap();
        assert_eq!(t.plan.order, ["B", "A"]);
        assert!(t.inputs.is_empty());
    }

    #[test]
    fn a_bad_template_names_its_fault() {
        let fault = |s: &str| template(s).unwrap_err().to_string();
        assert!(fault("---\nworkflow: x\n---\n").contains("mapping"));
        assert!(fault("---\nworkflow:\n  fodler: x\n---\n").contains("workflow.fodler"));
        assert!(
            fault("---\nworkflow:\n  order: [Nope]\n---\n## A\n::: {.content-hidden}\na\n:::\n")
                .contains("Nope")
        );
        assert!(
            fault("---\nworkflow:\n  order: [A]\n---\n## A\n::: {.content-hidden}\na\n:::\n## B\n::: {.content-hidden}\nb\n:::\n")
                .contains("`B` has an instruction")
        );
        assert!(
            fault("---\nworkflow: {}\n---\n## A\n::: {.content-hidden}\na\n:::\n## A\n")
                .contains("two sections")
        );
        assert!(fault("---\nworkflow: [\n---\n").contains("front matter"));
        assert!(
            fault("---\nparams: [a]\nworkflow: {}\n---\n").contains("`params:` must be a mapping")
        );
        assert!(fault("---\nparams: {a: [1]}\nworkflow: {}\n---\n").contains("`params.a`"));
    }

    #[test]
    fn a_run_is_a_folder_with_the_template_filled_in() {
        let dir = TempDir::new("workflow-create");
        let vault = Vault::open(&dir.0).unwrap();
        let inputs = [("topic".to_owned(), "Async \"Rust\": a/b".to_owned())];
        let entry = create(
            &vault,
            "workflows/research",
            TEMPLATE,
            &inputs,
            &Settings::default(),
            "2026-12-13",
        )
        .unwrap();
        assert_eq!(entry.id, "research/2026-12-13-async-rust-a-b/README");
        let text = fs::read_to_string(&entry.path).unwrap();
        let front = front_matter(&text).unwrap().unwrap();
        assert_eq!(
            front[&key("title")].as_str(),
            Some("Research: Async \"Rust\": a/b")
        );
        // Each input is a parameter of the run, its default where none was given.
        let params = &front[&key("params")];
        assert_eq!(params["topic"].as_str(), Some("Async \"Rust\": a/b"));
        assert_eq!(params["angle"].as_str(), Some("broad"));
        assert!(!text.contains("workflow:"), "{text}");
        assert!(text.contains(
            "run: {template: workflows/research, date: 2026-12-13, order: [Research Findings, \
             Sources, Summary], models: {steps: strong, pages: fast}}\n---\n"
        ));
        assert!(text.contains("---\nRun of [[workflows/research]] on 2026-12-13.\n\n## Summary"));
        // Instructions get the raw value; the folder the slug.
        assert!(
            text.contains("::: {.content-hidden}\nSearch for Async \"Rust\": a/b.\n:::"),
            "{text}"
        );

        // The same inputs again: a new folder beside the first.
        let again = create(
            &vault,
            "workflows/research",
            TEMPLATE,
            &inputs,
            &Settings::default(),
            "2026-12-13",
        )
        .unwrap();
        assert_eq!(again.id, "research/2026-12-13-async-rust-a-b-2/README");
    }

    #[test]
    fn a_run_needs_every_input_and_a_valid_folder() {
        let dir = TempDir::new("workflow-inputs");
        let vault = Vault::open(&dir.0).unwrap();
        let only_title = [("angle".to_owned(), "narrow".to_owned())];
        let e = create(
            &vault,
            "w",
            TEMPLATE,
            &only_title,
            &Settings::default(),
            "2026-12-13",
        )
        .unwrap_err();
        assert!(e.to_string().contains("`topic` needs a value"), "{e}");
        let hidden =
            "---\nworkflow:\n  folder: .secret\n---\n## A\n::: {.content-hidden}\na\n:::\n";
        assert!(create(&vault, "w", hidden, &[], &Settings::default(), "2026-12-13").is_err());
        // Without `folder`, a run goes beside the template: in its folder for a folder page.
        let plain = "---\nworkflow: {}\n---\n## A\n::: {.content-hidden}\na\n:::\n";
        let e = create(
            &vault,
            "Workflows/plain",
            plain,
            &[],
            &Settings::default(),
            "2026-12-13",
        )
        .unwrap();
        assert_eq!(e.id, "Workflows/plain/261213/README");
        let page =
            "---\nparams: {topic: ~}\nworkflow: {}\n---\n## A\n::: {.content-hidden}\na\n:::\n";
        let topic = [("topic".to_owned(), "Rust async".to_owned())];
        let e = create(
            &vault,
            "Workflows/review/README",
            page,
            &topic,
            &Settings::default(),
            "2026-11-14",
        )
        .unwrap();
        assert_eq!(e.id, "Workflows/review/261114-rust-async/README");
        // The run links its template, so the template's backlinks list its runs.
        fs::write(dir.0.join("Workflows/review/README.md"), page).unwrap();
        let mut index = crate::Index::open(&vault).unwrap();
        index.sync(&vault).unwrap();
        let runs: Vec<String> = index
            .backlinks("Workflows/review/README")
            .unwrap()
            .into_iter()
            .map(|b| b.src)
            .collect();
        assert_eq!(runs, ["Workflows/review/261114-rust-async/README"]);
    }

    #[test]
    fn steps_fill_in_run_order_until_none_is_left() {
        let dir = TempDir::new("workflow-fill");
        let vault = Vault::open(&dir.0).unwrap();
        let inputs = [
            ("title".to_owned(), "T".to_owned()),
            ("topic".to_owned(), "x".to_owned()),
        ];
        let entry = create(
            &vault,
            "workflows/research",
            TEMPLATE,
            &inputs,
            &Settings::default(),
            "2026-12-13",
        )
        .unwrap();
        let mut text = fs::read_to_string(&entry.path).unwrap();
        let names = |t: &str| -> Vec<String> {
            pending(t)
                .unwrap()
                .unwrap()
                .into_iter()
                .map(|s| s.name)
                .collect()
        };
        assert_eq!(names(&text), ["Research Findings", "Sources", "Summary"]);
        let first = &pending(&text).unwrap().unwrap()[0];
        assert_eq!(first.instruction, "Search for x.");

        text = fill(&text, "Research Findings", "\nFound **x**.\n\n").unwrap();
        assert!(
            text.contains(
                "## Research Findings\n\n::: {.content-hidden}\nSearch for x.\n:::\n\n\
                 Found **x**.\n\n## Sources"
            ),
            "{text}"
        );
        assert_eq!(names(&text), ["Sources", "Summary"]);
        assert!(fill(&text, "Research Findings", "again").is_err());
        assert!(fill(&text, "Sources", "  ").is_err());
        text = fill(&text, "Sources", "- a").unwrap();
        text = fill(&text, "Summary", "Short.").unwrap();
        assert!(names(&text).is_empty());
        assert_eq!(pending(TEMPLATE).unwrap(), None);
    }

    #[test]
    fn only_a_hidden_div_first_in_its_section_is_a_step() {
        let after = "---\nrun: {order: [A]}\n---\n## A\nText\n\n::: {.content-hidden}\nnote\n:::\n";
        assert_eq!(pending(after).unwrap(), Some(vec![]));
        let comment = "---\nrun: {}\n---\n## A\n<!-- a -->\n";
        assert_eq!(pending(comment).unwrap(), Some(vec![]));
        let other = "---\nrun: {}\n---\n## A\n::: {.callout-note}\na\n:::\n";
        assert_eq!(pending(other).unwrap(), Some(vec![]));
        let empty = "---\nrun: {}\n---\n## A\n::: {.content-hidden}\n:::\n";
        assert_eq!(pending(empty).unwrap(), Some(vec![]));
    }

    const WIKI: &str = "---\nparams: {topic: ~}\nworkflow:\n  order: [Outline, Pages, Overview]\n  \
        pages: {from: Outline, max: 2, words: 500}\n  models: {steps: strong, pages: fast}\n---\n\
        ## Overview\n\n::: {.content-hidden}\nOverview.\n:::\n\n## Outline\n\n::: {.content-hidden}\nOutline <% topic %> as `- [[slug|Title]]: scope`.\n:::\n\n\
        ## Pages\n\n::: {.content-hidden}\nWrite <% page %> in <% words %> words.\n:::\n";

    #[test]
    fn pages_and_models_are_read_with_defaults_and_checked() {
        let t = template(WIKI).unwrap().unwrap();
        let pages = t.plan.pages.clone().unwrap();
        assert_eq!(
            (
                pages.from.as_str(),
                pages.step.as_str(),
                pages.max,
                pages.words,
                pages.turns
            ),
            ("Outline", "Pages", 2, 500, 30)
        );
        assert_eq!(
            (t.plan.steps, t.plan.page_model),
            (Model::Role(Role::Strong), Model::Role(Role::Fast))
        );
        let plain = template("---\nworkflow: {}\n---\n## A\n::: {.content-hidden}\na\n:::\n")
            .unwrap()
            .unwrap();
        assert_eq!(plain.plan.pages, None);
        assert_eq!(
            (plain.plan.steps, plain.plan.page_model),
            (Model::Role(Role::Strong), Model::Role(Role::Fast))
        );

        let fault = |s: &str| template(s).unwrap_err().to_string();
        let swap = WIKI.replace("[Outline, Pages, Overview]", "[Pages, Outline, Overview]");
        assert!(fault(&swap).contains("`Outline` must run before `Pages`"));
        assert!(fault(&WIKI.replace("max: 2", "max: 0")).contains("pages.max"));
        assert!(fault(&WIKI.replace("words: 500", "wrods: 500")).contains("pages.wrods"));
        assert!(fault(&WIKI.replace("pages: fast", "pages: huge")).contains("models.pages"));
        // A template names roles; a run may name a model id.
        assert!(
            fault(&WIKI.replace("steps: strong", "steps: opus")).contains("`strong` or `fast`")
        );
        assert!(fault(&WIKI.replace("from: Outline", "from: Nope")).contains("must both be steps"));
        let budgeted = WIKI.replace("pages: fast}", "pages: fast}\n  budget: 2");
        assert_eq!(template(&budgeted).unwrap().unwrap().plan.budget, Some(2.0));
        assert!(fault(&budgeted.replace("budget: 2", "budget: lots")).contains("workflow.budget"));
    }

    #[test]
    fn run_settings_override_the_template_and_are_checked() {
        let dir = TempDir::new("workflow-settings");
        let vault = Vault::open(&dir.0).unwrap();
        let topic = [("topic".to_owned(), "owls".to_owned())];
        let settings = Settings {
            folder: Some("Research/<% topic %>".into()),
            max: Some(5),
            words: Some(2000),
            turns: None,
            steps: Some(Model::Id("claude-opus-5-5".into())),
            pages: Some(Model::Role(Role::Strong)),
            budget: Some(1.5),
        };
        let entry = create(
            &vault,
            "Workflows/w/README",
            WIKI,
            &topic,
            &settings,
            "2026-12-13",
        )
        .unwrap();
        assert_eq!(entry.id, "Research/owls/README");
        let text = fs::read_to_string(&entry.path).unwrap();
        let plan = run_state(&text).unwrap().unwrap().plan;
        let pages = plan.pages.clone().unwrap();
        assert_eq!((pages.max, pages.words, pages.turns), (5, 2000, 30));
        assert_eq!(plan.steps, Model::Id("claude-opus-5-5".into()));
        assert_eq!(plan.page_model, Model::Role(Role::Strong));

        // The models a run used replace its roles, and the rest of `run:` stays.
        let used = with_models(&text, "claude-opus-5-5", "claude-haiku-5-5").unwrap();
        let after = run_state(&used).unwrap().unwrap().plan;
        assert_eq!(after.page_model, Model::Id("claude-haiku-5-5".into()));
        assert_eq!((&after.order, &after.pages), (&plan.order, &plan.pages));
        assert!(used.contains("template: Workflows/w/README, date: 2026-12-13"));
        assert_eq!(after.budget, Some(1.5));
        let paid = with_spent(&used, 0.25).unwrap();
        let state = run_state(&paid).unwrap().unwrap();
        assert_eq!((state.spent, state.plan), (0.25, after));

        let fault = |settings: Settings| {
            create(
                &vault,
                "Workflows/w/README",
                WIKI,
                &topic,
                &settings,
                "2026-12-13",
            )
            .unwrap_err()
            .to_string()
        };
        let too_many = Settings {
            max: Some(51),
            ..Settings::default()
        };
        assert!(fault(too_many).contains("`pages.max` must be a whole number from 1 to 50"));
        let free = Settings {
            budget: Some(0.0),
            ..Settings::default()
        };
        assert!(fault(free).contains("`budget` must be a number of dollars"));
        let no_pages = Settings {
            words: Some(100),
            ..Settings::default()
        };
        let e = create(&vault, "w", TEMPLATE, &topic, &no_pages, "2026-12-13").unwrap_err();
        assert!(e.to_string().contains("no page step"), "{e}");
    }

    #[test]
    fn an_outline_names_pages_in_the_run_folder() {
        let dir = TempDir::new("workflow-pages");
        let vault = Vault::open(&dir.0).unwrap();
        let topic = [("topic".to_owned(), "owls".to_owned())];
        let entry = create(
            &vault,
            "Workflows/w/README",
            WIKI,
            &topic,
            &Settings::default(),
            "2026-12-13",
        )
        .unwrap();
        let folder = entry.id.trim_end_matches("/README").to_owned();
        let text = fs::read_to_string(&entry.path).unwrap();
        assert!(
            text.contains("pages: {from: Outline, step: Pages, max: 2, words: 500, turns: 30}")
        );
        let steps = pending(&text).unwrap().unwrap();
        let names: Vec<(&str, bool)> = steps
            .iter()
            .map(|s| (s.name.as_str(), s.pages.is_some()))
            .collect();
        assert_eq!(
            names,
            [("Outline", false), ("Pages", true), ("Overview", false)]
        );
        // `<% page %>` and `<% words %>` stay for the runner.
        assert_eq!(steps[1].instruction, "Write <% page %> in 500 words.");

        let limits = steps[1].pages.clone().unwrap();
        assert!(
            pages(&text, &folder, &limits)
                .unwrap_err()
                .to_string()
                .contains("not done")
        );
        let outline = "- [[Barn Owls|Barn owls]]: the common one\n- [[snowy]] - arctic\n\
                       - see [[projects/katib]]\n- [[Third]]\n- [[snowy|again]]";
        let text = fill(&text, "Outline", outline).unwrap();
        let (text, found) = pages(&text, &folder, &limits).unwrap();
        let ids: Vec<(&str, &str, &str)> = found
            .iter()
            .map(|p| (p.id.as_str(), p.title.as_str(), p.scope.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                (
                    "Workflows/w/261213-owls/barn-owls",
                    "Barn owls",
                    "the common one"
                ),
                ("Workflows/w/261213-owls/snowy", "snowy", "arctic"),
            ]
        );
        assert!(text.contains("- [[Workflows/w/261213-owls/barn-owls|Barn owls]]: the common one"));
        assert!(text.contains("see [[projects/katib]]"), "a reference stays");
        assert!(
            text.contains("\n- Third\n"),
            "a page past max keeps its title only"
        );
        // Linked again, the rewrite is stable.
        assert_eq!(pages(&text, &folder, &limits).unwrap().0, text);
        let none = fill(
            &fs::read_to_string(&entry.path).unwrap(),
            "Outline",
            "No links.",
        )
        .unwrap();
        assert!(
            pages(&none, &folder, &limits)
                .unwrap_err()
                .to_string()
                .contains("names no pages")
        );
    }

    #[test]
    fn a_summary_shows_a_template_a_run_or_a_fault() {
        let t = summary(TEMPLATE).unwrap();
        assert!(t.starts_with("**Workflow template**\n"), "{t}");
        assert!(
            t.contains("- Inputs: topic (required); angle = broad"),
            "{t}"
        );
        assert!(
            t.contains("- Steps: Research Findings, Sources, Summary"),
            "{t}"
        );
        let w = summary(WIKI).unwrap();
        assert!(
            w.contains("- Pages: up to 2 from Outline, about 500 words and 30 turns each"),
            "{w}"
        );
        assert!(
            w.contains("- Models: strong for steps, fast for pages"),
            "{w}"
        );

        let dir = TempDir::new("workflow-summary");
        let vault = Vault::open(&dir.0).unwrap();
        let topic = [("topic".to_owned(), "owls".to_owned())];
        let settings = Settings {
            budget: Some(2.0),
            ..Settings::default()
        };
        let entry = create(&vault, "w", TEMPLATE, &topic, &settings, "2026-12-13").unwrap();
        let text = fs::read_to_string(&entry.path).unwrap();
        let text = with_spent(&fill(&text, "Research Findings", "Found.").unwrap(), 0.5).unwrap();
        let r = summary(&text).unwrap();
        assert!(r.starts_with("**Workflow run**\n"), "{r}");
        assert!(
            r.contains("- Steps: Research Findings, Sources (to do), Summary (to do)"),
            "{r}"
        );
        assert!(r.contains("- Spent: $0.50 of $2"), "{r}");

        let bad = summary("---\nworkflow:\n  fodler: x\n---\n").unwrap();
        assert!(bad.contains("workflow.fodler"), "{bad}");
        assert_eq!(summary("---\ntitle: x\n---\n"), None);
    }

    #[test]
    fn substitution_is_one_pass_and_keeps_the_rest() {
        let values = [("a", "<% b %>"), ("b", "x")];
        assert_eq!(
            substitute("<% a %> <% b %> <%b%> <% c %> {.callout} 50% <%", &values),
            "<% b %> x x <% c %> {.callout} 50% <%"
        );
    }

    #[test]
    fn slugs_are_path_safe() {
        assert_eq!(slug("  Hello, World!  "), "hello-world");
        assert_eq!(slug("../.."), "untitled");
        assert_eq!(slug("Über café"), "über-café");
        assert_eq!(slug(&"a".repeat(80)).len(), 60);
    }
}
