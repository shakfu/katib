# TODO

## Critical

## High

## Medium

### Quarto

- [ ] Add query objects: Since katib also aims to be easy to use for non-technical users, there should be an an 'insert' menu which inserts query objects which are rendered when the caret is no on the same line as them. For example, and this could be a simple python call: `abc.profitloss_table(year=2026)` renders this table in the document. This is typical of quarto code blocks.

### Appearances

- [ ] Add support for themesi
- [ ] Add support for fonts

### Agent Subsystem

- [x] Select text -> righ-click -> send as prompt to current agent / model

### Sidebar

- [x] Hoist a folder from its menu; unhoist from the toolbar button or the right-click menus
- [x] Breadcrumb trail over the note; a folder crumb hoists it, the hoisted one is grey
- [x] A refresh no longer reopens a collapsed folder holding the open note

### Editor performance

- [x] Optimize dependencies in dev builds
- [x] Re-project a note only when its text changes or the caret enters another block

## Low

### Editor performance

- [ ] Virtualize live mode (render only visible segments) if long notes jitter in release builds
- [ ] `opt-level = 1` for `katib-core` and `katib-editor` in dev builds; typing still costs 8.4 ms per key in debug
- [ ] Show `LiveEditor::stats` frame times in the status bar behind an environment variable

### Testing

- [ ] A GPUI test harness, to cover tree selection and expansion (the collapsed-folder fix has no test)
