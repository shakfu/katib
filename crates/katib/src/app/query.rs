//! The query form: pick a method from the compute service's catalog, fill its
//! parameters, and write the query cell (docs/dev/computations.md section 6).

use std::ops::Range;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    searchable_list::SearchableVec,
    select::{Select, SelectEvent, SelectState},
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use katib_core::compute::{
    Cell,
    query::{self, Call, Catalog, ParamKind},
};

use super::{Katib, notify_error};
use crate::pane::NotePane;

type Choice = SelectState<SearchableVec<SharedString>>;

/// Where the form writes its cell.
#[derive(Clone)]
enum Target {
    Insert,
    /// The query cell at `cell`, which held `was` when the form opened.
    Replace {
        cell: Range<usize>,
        was: String,
    },
}

enum Field {
    Text(Entity<InputState>),
    Choice(Entity<Choice>),
}

pub(super) struct QueryForm {
    catalog: Catalog,
    /// "Object: method" per row of `picker`, with its object and method index.
    rows: Vec<(SharedString, usize, usize)>,
    picker: Entity<Choice>,
    chosen: Option<(usize, usize)>,
    fields: Vec<Field>,
    error: Option<String>,
    pane: WeakEntity<NotePane>,
    target: Target,
    _subscription: Subscription,
}

impl Katib {
    /// Fetch the catalog, then open the form: blank to insert at the caret, or on the query
    /// cell `edit`.
    pub(super) fn open_query(
        &mut self,
        edit: Option<Cell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.pane().cloned() else {
            return notify_error(window, cx, "Open a note to insert a query.".into());
        };
        let Some(service) = pane.read(cx).service().cloned() else {
            return notify_error(
                window,
                cx,
                "This vault names no compute service. Add `[compute] url = \"...\"` to \
                 .katib/config.toml."
                    .into(),
            );
        };
        cx.spawn_in(window, async move |this, cx| {
            let fetched = cx
                .background_spawn(async move {
                    let (url, token) = service.endpoint()?;
                    let json = crate::compute::catalog(&url, token.as_deref())?;
                    query::parse_catalog(&json)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match fetched {
                Ok(catalog) => this.show_query(catalog, pane.downgrade(), edit, window, cx),
                Err(e) => notify_error(window, cx, e),
            });
        })
        .detach();
    }

    fn show_query(
        &mut self,
        catalog: Catalog,
        pane: WeakEntity<NotePane>,
        edit: Option<Cell>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows: Vec<(SharedString, usize, usize)> = catalog
            .objects
            .iter()
            .enumerate()
            .flat_map(|(oi, o)| {
                o.methods.iter().enumerate().map(move |(mi, m)| {
                    (
                        SharedString::from(format!("{}: {}", o.label, m.label)),
                        oi,
                        mi,
                    )
                })
            })
            .collect();
        if rows.is_empty() {
            return notify_error(window, cx, "The compute service lists no queries.".into());
        }
        let call = edit
            .as_ref()
            .and_then(|cell| query::parse_call(&cell.lang, &cell.code));
        let found = call.as_ref().and_then(|c| {
            let (o, m) = catalog.find(c)?;
            rows.iter().find(|(_, oi, mi)| {
                catalog.objects[*oi] == *o && catalog.objects[*oi].methods[*mi] == *m
            })
        });
        if edit.is_some() && found.is_none() {
            return notify_error(
                window,
                cx,
                "The compute service's catalog does not list this query's method.".into(),
            );
        }
        let labels: Vec<SharedString> = rows.iter().map(|(l, _, _)| l.clone()).collect();
        let initial = found.map(|(l, _, _)| l.clone());
        let picker = cx.new(|cx| {
            let mut state =
                SelectState::new(SearchableVec::new(labels), None, window, cx).searchable(true);
            if let Some(label) = &initial {
                state.set_selected_value(label, window, cx);
            }
            state
        });
        let subscription = cx.subscribe_in(
            &picker,
            window,
            |this, _, event: &SelectEvent<SearchableVec<SharedString>>, window, cx| {
                if let SelectEvent::Confirm(Some(label)) = event {
                    this.choose_query(label, None, window, cx);
                }
            },
        );
        let target = match edit {
            Some(cell) => Target::Replace {
                cell: cell.range,
                was: cell.code,
            },
            None => Target::Insert,
        };
        let replacing = matches!(target, Target::Replace { .. });
        self.query = Some(QueryForm {
            catalog,
            rows,
            picker,
            chosen: None,
            fields: Vec::new(),
            error: None,
            pane,
            target,
            _subscription: subscription,
        });
        if let Some(label) = initial {
            self.choose_query(&label, call.as_ref(), window, cx);
        }
        let this = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (this, submit) = (this.clone(), this.clone());
            dialog
                .title(if replacing {
                    "Edit query"
                } else {
                    "Insert query"
                })
                .w(px(520.))
                .on_close({
                    let this = this.clone();
                    move |_, _, cx| {
                        let _ = this.update(cx, |this, _| this.query = None);
                    }
                })
                .content(move |content, _, cx| {
                    let Some(katib) = this.upgrade() else {
                        return content;
                    };
                    content.child(query_body(katib.read(cx), cx))
                })
                .footer(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("cancel")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .primary()
                                .label(if replacing { "Update" } else { "Insert" })
                                .on_click(move |_, window, cx| {
                                    let _ =
                                        submit.update(cx, |this, cx| this.submit_query(window, cx));
                                }),
                        ),
                )
        });
    }

    /// Show the parameters of the method labelled `label`, filled from `call` or the defaults.
    fn choose_query(
        &mut self,
        label: &SharedString,
        call: Option<&Call>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &mut self.query else {
            return;
        };
        let Some(&(_, oi, mi)) = form.rows.iter().find(|(l, _, _)| l == label) else {
            return;
        };
        let method = &form.catalog.objects[oi].methods[mi];
        let values = query::values(method, call);
        form.fields = method
            .params
            .iter()
            .zip(values)
            .map(|(param, value)| {
                let choices: Vec<String> = match param.kind {
                    ParamKind::Bool if param.choices.is_empty() => {
                        vec!["True".into(), "False".into()]
                    }
                    _ => param.choices.clone(),
                };
                if choices.is_empty() {
                    Field::Text(cx.new(|cx| InputState::new(window, cx).default_value(value)))
                } else {
                    let items: Vec<SharedString> = choices.into_iter().map(Into::into).collect();
                    let value = SharedString::from(value);
                    Field::Choice(cx.new(|cx| {
                        let mut state =
                            SelectState::new(SearchableVec::new(items), None, window, cx);
                        state.set_selected_value(&value, window, cx);
                        state
                    }))
                }
            })
            .collect();
        form.chosen = Some((oi, mi));
        form.error = None;
        cx.notify();
    }

    fn submit_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.query else {
            return;
        };
        let Some((oi, mi)) = form.chosen else {
            form.error = Some("Choose a query.".into());
            return cx.notify();
        };
        let values: Vec<String> = form
            .fields
            .iter()
            .map(|f| match f {
                Field::Text(input) => input.read(cx).value().to_string(),
                Field::Choice(select) => select
                    .read(cx)
                    .selected_value()
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            })
            .collect();
        let object = form.catalog.objects[oi].clone();
        let code = match query::call(&object, &object.methods[mi], &values) {
            Ok(code) => code,
            Err(e) => {
                form.error = Some(e);
                return cx.notify();
            }
        };
        let (pane, target) = (form.pane.clone(), form.target.clone());
        let written = pane.update(cx, |pane, cx| match target {
            Target::Insert => {
                pane.insert_query(&object, &code, window, cx);
                Ok(())
            }
            Target::Replace { cell, was } => {
                pane.replace_query(cell, &was, &object, &code, window, cx)
            }
        });
        match written {
            Ok(Ok(())) => {
                self.query = None;
                window.close_dialog(cx);
            }
            Ok(Err(e)) => {
                if let Some(form) = &mut self.query {
                    form.error = Some(e);
                }
                cx.notify();
            }
            Err(_) => {
                self.query = None;
                window.close_dialog(cx);
                notify_error(
                    window,
                    cx,
                    "The note was closed; nothing was written.".into(),
                );
            }
        }
    }
}

/// The form: the query picker, then the chosen method's description and parameters.
fn query_body(katib: &Katib, cx: &App) -> AnyElement {
    let Some(form) = &katib.query else {
        return div().into_any_element();
    };
    let theme = cx.theme();
    let method = form
        .chosen
        .map(|(oi, mi)| &form.catalog.objects[oi].methods[mi]);
    v_flex()
        .gap_3()
        .child(
            Select::new(&form.picker)
                .accessibility_label("Query")
                .search_placeholder("Search queries")
                .placeholder("Choose a query"),
        )
        .when_some(method.filter(|m| !m.doc.is_empty()), |col, m| {
            col.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(m.doc.clone()),
            )
        })
        .when_some(method, |col, m| {
            col.children(m.params.iter().zip(&form.fields).map(|(param, field)| {
                let control = match field {
                    Field::Text(input) => Input::new(input).small().into_any_element(),
                    Field::Choice(select) => Select::new(select)
                        .small()
                        .accessibility_label(param.label.clone())
                        .into_any_element(),
                };
                h_flex()
                    .gap_3()
                    .child(div().w(px(140.)).text_sm().child(param.label.clone()))
                    .child(div().flex_1().child(control))
            }))
        })
        .when_some(form.error.clone(), |col, e| {
            col.child(div().text_sm().text_color(theme.danger).child(e))
        })
        .into_any_element()
}
