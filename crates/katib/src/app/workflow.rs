//! Running a workflow from the window (docs/dev/workflows.md). On a template, "Run workflow"
//! asks for its inputs and, folded away, this run's settings; then it creates the run folder,
//! opens its README and fills it. On a run with steps left, it fills those. The README reloads
//! as each step lands, so the open tab shows the progress.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    notification::Notification,
    select::{SearchableVec, Select, SelectState},
    v_flex,
};
use gpui_kit::*;
use katib_agent::machine;
use katib_agent::workflow::{self as runner, Progress, Spend};
use katib_agent::{Cancel, Choice};
use katib_core::workflow::{self, Model, Settings, Template};

use super::{Katib, notify_error};

/// The run in progress.
pub(super) struct Running {
    readme: String,
    label: String,
    cancel: Cancel,
    spent: Option<Spend>,
}

type ModelSelect = Entity<SelectState<SearchableVec<SharedString>>>;

/// A model field: this provider's listed models, or typed text for a provider with no list.
#[derive(Clone)]
enum ModelField {
    List(ModelSelect),
    Text(Entity<InputState>),
}

/// The run dialog's fields.
#[derive(Clone)]
struct RunFields {
    inputs: Vec<(String, Entity<InputState>)>,
    folder: Entity<InputState>,
    /// Max pages, words and turns, for a template with a page step.
    pages: Option<[Entity<InputState>; 3]>,
    /// Each field with the model it shows first: a change from it overrides the role.
    steps: (ModelField, Option<String>),
    page_model: Option<(ModelField, Option<String>)>,
    /// USD; empty is none.
    budget: Entity<InputState>,
    /// Whether the settings are shown.
    open: Rc<Cell<bool>>,
}

impl RunFields {
    fn new(id: &str, template: &Template, window: &mut Window, cx: &mut Context<Katib>) -> Self {
        let text =
            |value: String, placeholder: String, window: &mut Window, cx: &mut Context<Katib>| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(value)
                        .placeholder(placeholder)
                })
            };
        let inputs = template
            .inputs
            .iter()
            .map(|input| {
                let field = match &input.default {
                    Some(default) => text(default.clone(), String::new(), window, cx),
                    None => text(String::new(), "Required".into(), window, cx),
                };
                (input.name.clone(), field)
            })
            .collect();
        let folder = text(
            String::new(),
            workflow::folder_pattern(id, template),
            window,
            cx,
        );
        let pages = template.plan.pages.as_ref().map(|p| {
            [p.max.to_string(), p.words.to_string(), p.turns.to_string()]
                .map(|v| text(v, String::new(), window, cx))
        });
        let memory = machine::Memory::load(machine::config_dir().as_deref());
        let budget = text(
            template
                .plan
                .budget
                .map(|b| b.to_string())
                .unwrap_or_default(),
            match memory.workflow_cap() {
                Some(cap) => format!("None: this machine caps a run at ${cap}"),
                None => "None".into(),
            },
            window,
            cx,
        );
        let provider = memory.provider().map(String::from);
        let listed = provider
            .as_deref()
            .map(|p| machine::models(machine::config_dir().as_deref(), p).ids)
            .unwrap_or_default();
        let model = |m: &Model, window: &mut Window, cx: &mut Context<Katib>| {
            let default = provider.as_deref().and_then(|p| match m {
                Model::Role(role) => memory
                    .role_model_or_default(p, *role)
                    .or_else(|| memory.model(p)),
                Model::Id(id) => Some(id.clone()),
            });
            let field = if listed.is_empty() {
                let shown = default
                    .clone()
                    .unwrap_or_else(|| format!("the {} model", m.name()));
                ModelField::Text(text(String::new(), shown, window, cx))
            } else {
                let items: Vec<SharedString> =
                    listed.iter().cloned().map(SharedString::from).collect();
                let select = cx.new(|cx| {
                    let mut s = SelectState::new(SearchableVec::new(items), None, window, cx)
                        .searchable(true);
                    if let Some(d) = &default {
                        s.set_selected_value(&SharedString::from(d.clone()), window, cx);
                    }
                    s
                });
                ModelField::List(select)
            };
            (field, default)
        };
        let steps = model(&template.plan.steps, window, cx);
        let page_model = template
            .plan
            .pages
            .as_ref()
            .map(|_| model(&template.plan.page_model, window, cx));
        Self {
            inputs,
            folder,
            pages,
            steps,
            page_model,
            budget,
            open: Rc::new(Cell::new(false)),
        }
    }

    fn values(&self, cx: &App) -> Vec<(String, String)> {
        self.inputs
            .iter()
            .map(|(n, i)| (n.clone(), i.read(cx).value().to_string()))
            .collect()
    }

    /// The settings changed from the template's, or why a field is not a value.
    fn settings(&self, cx: &App) -> Result<Settings, String> {
        let number = |input: &Entity<InputState>, label: &str| {
            let text = input.read(cx).value().trim().to_owned();
            match text.is_empty() {
                true => Ok(None),
                false => text
                    .parse::<u32>()
                    .map(Some)
                    .map_err(|_| format!("{label} must be a whole number")),
            }
        };
        let model = |(field, default): &(ModelField, Option<String>)| match field {
            ModelField::List(select) => select
                .read(cx)
                .selected_value()
                .map(|v| v.to_string())
                .filter(|v| Some(v) != default.as_ref())
                .map(Model::Id),
            ModelField::Text(input) => {
                let text = input.read(cx).value().trim().to_owned();
                (!text.is_empty()).then(|| Model::named(&text))
            }
        };
        let folder = self.folder.read(cx).value().trim().to_owned();
        let budget = self.budget.read(cx).value();
        let budget = budget.trim().trim_start_matches('$');
        let budget = match budget.is_empty() {
            true => None,
            false => Some(
                budget
                    .parse::<f64>()
                    .map_err(|_| "Budget must be a number of dollars".to_owned())?,
            ),
        };
        let mut settings = Settings {
            folder: (!folder.is_empty()).then_some(folder),
            steps: model(&self.steps),
            pages: self.page_model.as_ref().and_then(model),
            budget,
            ..Settings::default()
        };
        if let Some([max, words, turns]) = &self.pages {
            settings.max = number(max, "Max pages")?.map(|n| n as usize);
            settings.words = number(words, "Words per page")?;
            settings.turns = number(turns, "Turns per page")?;
        }
        Ok(settings)
    }

    /// The settings, folded under a toggle.
    fn render(&self, cx: &App) -> AnyElement {
        let open = self.open.clone();
        let toggle = Button::new("run-settings")
            .ghost()
            .small()
            .icon(match open.get() {
                true => IconName::ChevronDown,
                false => IconName::ChevronRight,
            })
            .label("Run settings")
            .on_click(move |_, window, _| {
                open.set(!open.get());
                window.refresh();
            });
        let row = |label: &str, field: AnyElement| {
            v_flex()
                .gap_1()
                .child(div().text_sm().child(label.to_owned()))
                .child(field)
        };
        let model = |field: &ModelField| match field {
            ModelField::List(select) => Select::new(select)
                .small()
                .search_placeholder("Search models")
                .into_any_element(),
            ModelField::Text(input) => Input::new(input).small().into_any_element(),
        };
        let mut rows = v_flex().gap_3().child(toggle);
        if self.open.get() {
            rows = rows.child(row(
                "Folder",
                Input::new(&self.folder).small().into_any_element(),
            ));
            rows = rows.child(row(
                "Budget, USD",
                Input::new(&self.budget).small().into_any_element(),
            ));
            rows = rows.child(row("Steps model", model(&self.steps.0)));
            if let Some((field, _)) = &self.page_model {
                rows = rows.child(row("Pages model", model(field)));
            }
            if let Some([max, words, turns]) = &self.pages {
                rows = rows.child(
                    h_flex()
                        .gap_2()
                        .child(row("Max pages", Input::new(max).small().into_any_element()))
                        .child(row(
                            "Words per page",
                            Input::new(words).small().into_any_element(),
                        ))
                        .child(row(
                            "Turns per page",
                            Input::new(turns).small().into_any_element(),
                        )),
                );
            }
            rows = rows.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        "For this run only; the template keeps its own. The run's README \
                         records them, and a resume uses them.",
                    ),
            );
        }
        rows.into_any_element()
    }
}

impl Katib {
    /// Run the open note: a template starts a run, a run fills its steps left.
    pub(super) fn run_workflow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.open_id(cx) else {
            return;
        };
        self.save_open(cx);
        let text = match self
            .vault
            .entry(&id)
            .map_err(|e| e.to_string())
            .and_then(|e| std::fs::read_to_string(e.path).map_err(|e| e.to_string()))
        {
            Ok(text) => text,
            Err(e) => return notify_error(window, cx, e),
        };
        let template = match workflow::template(&text) {
            Ok(template) => template,
            Err(e) => return notify_error(window, cx, format!("{id}: {e}")),
        };
        if let Some(template) = template {
            return self.prompt_run(id, text, &template, window, cx);
        }
        match workflow::pending(&text) {
            Ok(Some(steps)) if steps.is_empty() => window.push_notification(
                Notification::info(format!("Every step of {id} is filled")),
                cx,
            ),
            Ok(Some(_)) => self.fill_run(id, window, cx),
            Ok(None) => notify_error(
                window,
                cx,
                format!(
                    "{id} is no workflow: a template has a `workflow:` front matter mapping, \
                     a run a `run:` one"
                ),
            ),
            Err(e) => notify_error(window, cx, format!("{id}: {e}")),
        }
    }

    /// Ask for each input of template `id`, and offer this run's settings; then start a run.
    fn prompt_run(
        &mut self,
        id: String,
        text: String,
        template: &Template,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fields = RunFields::new(&id, template, window, cx);
        let this = cx.weak_entity();
        let title = format!("Run {id}");
        window.open_dialog(cx, move |dialog, _, cx| {
            let rows = fields.inputs.iter().map(|(name, input)| {
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(name.clone()))
                    .child(Input::new(input))
            });
            let settings = fields.render(cx);
            let (fields, this, id, text) = (fields.clone(), this.clone(), id.clone(), text.clone());
            dialog
                .title(title.clone())
                .w(px(520.))
                .child(
                    v_flex().gap_3().children(rows).child(settings).child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(
                                "Each step runs unattended on this machine's models. Steps \
                                     read the vault and the web; they write only in the new run \
                                     folder.",
                            ),
                    ),
                )
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("run").primary().label("Run").on_click(
                            move |_, window, cx| {
                                let values = fields.values(cx);
                                let settings = match fields.settings(cx) {
                                    Ok(settings) => settings,
                                    Err(e) => return notify_error(window, cx, e),
                                };
                                let _ = this.update(cx, |this, cx| {
                                    this.start_run(&id, &text, &values, &settings, window, cx)
                                });
                            },
                        )),
                )
        });
    }

    /// Create a run of template `id`, open its README, and fill it. The dialog stays open
    /// while an input is missing.
    fn start_run(
        &mut self,
        id: &str,
        text: &str,
        values: &[(String, String)],
        settings: &Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.running.is_some() {
            return notify_error(window, cx, "A workflow is already running".into());
        }
        let today = jiff::ZonedDateTime::now().date().to_string();
        let readme = match workflow::create(&self.vault, id, text, values, settings, &today) {
            Ok(readme) => readme,
            Err(e) => return notify_error(window, cx, e.to_string()),
        };
        window.close_dialog(cx);
        if let Err(e) = self.index.borrow_mut().sync(&self.vault) {
            notify_error(window, cx, e.to_string());
        }
        self.open(&readme.id, window, cx);
        self.fill_run(readme.id, window, cx);
    }

    /// Fill the steps left in run `readme`, on a thread of its own.
    fn fill_run(&mut self, readme: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return notify_error(window, cx, "A workflow is already running".into());
        }
        let (progress, cancel) =
            runner::spawn(self.vault.clone(), readme.clone(), Choice::default());
        self.running = Some(Running {
            readme: readme.clone(),
            label: format!("Running {readme}"),
            cancel,
            spent: None,
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = progress.recv().await {
                let done = matches!(event, Progress::Done(_));
                let _ = this.update_in(cx, |this, window, cx| this.on_progress(event, window, cx));
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_progress(&mut self, event: Progress, window: &mut Window, cx: &mut Context<Self>) {
        let Some(running) = &mut self.running else {
            return;
        };
        match event {
            Progress::Step { index, total, name } => {
                running.label =
                    format!("{}: step {} of {total}, {name}", running.readme, index + 1);
            }
            Progress::Page {
                index,
                total,
                title,
            } => {
                running.label =
                    format!("{}: page {} of {total}, {title}", running.readme, index + 1);
            }
            Progress::Spent(spend) => running.spent = Some(spend),
            Progress::Tool { name, detail } => {
                let base = running
                    .label
                    .split(" (")
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                running.label = match detail {
                    Some(d) => format!("{base} ({name} {d})"),
                    None => format!("{base} ({name})"),
                };
            }
            Progress::Done(result) => {
                let readme = running.readme.clone();
                let spent = running
                    .spent
                    .map_or_else(String::new, |s| format!(", spent {s}"));
                self.running = None;
                if let Err(e) = self.index.borrow_mut().sync(&self.vault) {
                    notify_error(window, cx, e.to_string());
                }
                match result {
                    Ok(spend) => window.push_notification(
                        Notification::info(format!("Workflow finished: {readme}, spent {spend}")),
                        cx,
                    ),
                    Err(e) if e == "cancelled" => window.push_notification(
                        Notification::info(format!("Workflow cancelled: {readme}{spent}")),
                        cx,
                    ),
                    Err(e) => notify_error(window, cx, format!("{readme} stopped{spent}: {e}")),
                }
            }
        }
        cx.notify();
    }

    /// The status bar's workflow state and its "Cancel" button.
    pub(super) fn workflow_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let running = self.running.as_ref()?;
        let cancel = running.cancel.clone();
        Some(
            h_flex()
                .gap_1()
                .child(
                    Button::new("workflow-state")
                        .ghost()
                        .xsmall()
                        .loading(true)
                        .label(match running.spent {
                            Some(spent) => format!("{} - {spent}", running.label),
                            None => running.label.clone(),
                        }),
                )
                .child(
                    Button::new("workflow-cancel")
                        .xsmall()
                        .label("Cancel")
                        .on_click(cx.listener(move |_, _, _, _| cancel.cancel())),
                )
                .into_any_element(),
        )
    }
}
