//! Exporting a note to HTML, PDF, Word, EPUB or GitHub markdown with Quarto
//! (design.md section 8).
//!
//! The note is staged as `.qmd` in a temporary folder, beside copies of the
//! files it links to, so its relative links resolve as in the vault. Links to
//! other notes become their label: a single output file has nowhere for them
//! to go. Quarto runs from the staged note's folder, since an embedded HTML
//! render fails from any other.
//!
//! With a compute service, an export shows what live mode shows: each cell's code
//! and cached outputs, as its Quarto options say (docs/dev/computations.md section 8).
//!
//! A plain export runs no code: the staged front matter names the markdown
//! engine and drops `jupyter` and `knitr`, each of which starts its engine
//! even with no cells, and which Quarto's `-M` does not override. Code cells
//! print as code, and neither R nor Python is needed. A run
//! executes the cells in the note's own vault folder, so relative data paths
//! work; synced notes can carry anyone's code, so running is always asked for.
//!
//! `render_q2` renders plain HTML and Reveal.js with a `q2` process before Quarto
//! (docs/dev/q2-integration.md, `q2-proc` variant).

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use base64::Engine as _;

pub mod preview;

use crate::{
    Index, IndexError, LinkKind, Target, Vault, VaultError,
    compute::{self, Output, Record},
    front,
    manage::label_span,
    md,
    note::{parse, slug},
    paths::relative_path,
};

/// Vault-wide Quarto options under `.katib/`; a note's front matter wins.
pub const DEFAULTS: &str = "quarto.yml";

/// How long a plain export may take.
pub const TIMEOUT: Duration = Duration::from_secs(120);
/// How long a run may take: its code can be slow.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Html,
    Pdf,
    Docx,
    Epub,
    Gfm,
    Revealjs,
    Pptx,
}

impl Format {
    pub const ALL: [Self; 7] = [
        Self::Html,
        Self::Pdf,
        Self::Docx,
        Self::Epub,
        Self::Gfm,
        Self::Revealjs,
        Self::Pptx,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Html => "HTML",
            Self::Pdf => "PDF",
            Self::Docx => "Word",
            Self::Epub => "EPUB",
            Self::Gfm => "GitHub markdown",
            Self::Revealjs => "Slides (HTML)",
            Self::Pptx => "PowerPoint",
        }
    }

    /// Quarto's `--to`. `typst` writes a PDF, with Typst bundled in Quarto;
    /// `typst-pdf` would too, but ignores the note's `format: typst` options.
    pub fn to(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Pdf => "typst",
            Self::Docx => "docx",
            Self::Epub => "epub",
            Self::Gfm => "gfm",
            Self::Revealjs => "revealjs",
            Self::Pptx => "pptx",
        }
    }

    /// Whether the output is one HTML file with its images and scripts inside.
    fn embeds(self) -> bool {
        matches!(self, Self::Html | Self::Revealjs)
    }

    pub fn ext(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Epub => "epub",
            Self::Gfm => "md",
            Self::Revealjs => "html",
            Self::Pptx => "pptx",
        }
    }
}

#[derive(Debug)]
pub enum ExportError {
    Vault(VaultError),
    Index(IndexError),
    Io(PathBuf, io::Error),
    NoQuarto,
    /// Quarto exited with an error; the text is the end of its log.
    Failed(String),
    /// q2 exited with an error; the text is its diagnostics.
    Q2(String),
    TimedOut(Duration),
    Cancelled,
    /// An unknown `${name}` in the front matter.
    Variable(String),
    /// A GitHub export refused to write to this folder, for the reason given.
    Destination(PathBuf, &'static str),
    /// The compute service failed, or the note's cell results are not ready.
    Compute(String),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vault(e) => write!(f, "{e}"),
            Self::Index(e) => write!(f, "{e}"),
            Self::Io(p, e) => write!(f, "{}: {e}", p.display()),
            Self::NoQuarto => write!(f, "quarto was not found; see https://quarto.org"),
            Self::Failed(log) => write!(f, "quarto failed: {log}"),
            Self::Q2(e) => write!(f, "q2 failed: {e}"),
            Self::TimedOut(d) => write!(f, "quarto took longer than {} s", d.as_secs()),
            Self::Cancelled => write!(f, "cancelled"),
            Self::Variable(e) => write!(f, "{e}"),
            Self::Destination(p, why) => write!(f, "{} {why}", p.display()),
            Self::Compute(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ExportError {}

impl From<VaultError> for ExportError {
    fn from(e: VaultError) -> Self {
        Self::Vault(e)
    }
}

impl From<IndexError> for ExportError {
    fn from(e: IndexError) -> Self {
        Self::Index(e)
    }
}

/// A note staged for Quarto. The staging folder is removed on drop.
#[derive(Debug)]
pub struct Staged {
    dir: PathBuf,
    /// The staged `.qmd`, at the note's id under `dir`.
    input: PathBuf,
    /// Its text, before a plain export sets the engine.
    text: String,
    /// `.katib/quarto.yml` with its variables expanded, if the vault has one.
    defaults: Option<String>,
    /// The note's folder in the vault, where a run executes.
    folder: PathBuf,
    /// Where the output goes: `<out>/<id>` without an extension.
    out: PathBuf,
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// `stage_into` the vault's `.katib/out/`.
pub fn stage(vault: &Vault, index: &Index, id: &str) -> Result<Staged, ExportError> {
    stage_into(vault, index, id, &vault.katib_dir()?.join("out"))
}

/// Copy note `id` and the files it links to into a new staging folder. The
/// output will go to `out/<id>.<ext>`.
pub fn stage_into(
    vault: &Vault,
    index: &Index,
    id: &str,
    out: &Path,
) -> Result<Staged, ExportError> {
    let entry = vault.entry(id)?;
    let io = |p: &Path| {
        let p = p.to_owned();
        move |e| ExportError::Io(p, e)
    };
    let text = fs::read_to_string(&entry.path).map_err(io(&entry.path))?;
    let home = std::env::home_dir().map(|h| h.to_string_lossy().replace('\\', "/"));
    let (text, mut files) = prepare(&text, id, vault, index, home.as_deref())?;
    let katib = vault.katib_dir()?;
    let defaults_path = katib.join(DEFAULTS);
    let defaults = match fs::read_to_string(&defaults_path) {
        Ok(yaml) => {
            let (yaml, named) = expand_yaml(&yaml, id, vault, home.as_deref())
                .map_err(|e| ExportError::Variable(format!(".katib/{DEFAULTS}: {e}")))?;
            files.extend(named);
            Some(yaml)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(ExportError::Io(defaults_path, e)),
    };
    let dir = private_dir("export")?;
    let staged = Staged {
        input: dir.join(format!("{id}.qmd")),
        text,
        defaults,
        folder: entry.path.parent().unwrap_or(vault.root()).to_owned(),
        out: out.join(id),
        dir,
    };
    let mkdir = |to: &Path| {
        let parent = to.parent().unwrap_or(&staged.dir);
        fs::create_dir_all(parent).map_err(io(parent))
    };
    for file in &files {
        let (from, to) = (vault.root().join(file), staged.dir.join(file));
        mkdir(&to)?;
        fs::copy(&from, &to).map_err(io(&from))?;
    }
    mkdir(&staged.input)?;
    Ok(staged)
}

/// A new temporary folder, `katib-<what>-...`, readable by this user only.
fn private_dir(what: &str) -> Result<PathBuf, ExportError> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // Not under `.katib/`: Quarto ignores a project file in a hidden folder.
        let dir = std::env::temp_dir().join(format!("katib-{what}-{}-{n}", std::process::id()));
        // A new folder only: in a shared `/tmp` another user could have put a link at
        // that name.
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(ExportError::Io(dir, e)),
        }
    }
}

/// `text` (note `id`) as Quarto should read it, and the vault files that its
/// links or front matter name. Links to notes, folders and missing targets
/// become their label; a wiki link to a heading here becomes a `#slug` link.
/// In front matter, `${VAULT}` and `${HOME}` are expanded (see `expand`).
fn prepare(
    text: &str,
    id: &str,
    vault: &Vault,
    index: &Index,
    home: Option<&str>,
) -> Result<(String, Vec<String>), ExportError> {
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut files = Vec::new();
    for link in parse(text).links {
        let s = &text[link.range.clone()];
        match link.kind {
            LinkKind::External => {}
            LinkKind::Wiki => {
                let inner = &s[2..s.len() - 2];
                let (reference, label) = match inner.split_once('|') {
                    Some((r, l)) => (r.strip_suffix('\\').unwrap_or(r), Some(l)),
                    None => (inner, None),
                };
                let shown = label.unwrap_or(reference).trim().to_owned();
                let new = match &link.fragment {
                    Some(f) if link.target.is_empty() => format!("[{shown}](#{})", slug(f)),
                    _ => shown,
                };
                edits.push((link.range.clone(), new));
            }
            // A `#heading` link stays, as Quarto gives headings the same ids.
            LinkKind::Markdown if link.target.is_empty() => {}
            LinkKind::Markdown => match index.resolve(id, &link)? {
                Target::File(path) if vault.root().join(&path).is_file() => files.push(path),
                _ => {
                    let label = label_span(s).map_or("", |(a, b)| &s[a..b]);
                    edits.push((link.range.clone(), label.to_owned()));
                }
            },
        }
    }
    let mut out = text.to_owned();
    for (range, new) in edits.into_iter().rev() {
        out.replace_range(range, &new);
    }
    // Files the front matter names, such as `bibliography: refs.bib`.
    if let Some(n) = md::parse(text).first()
        && n.kind == md::Kind::FrontMatter
    {
        let (block, named) = expand_yaml(&text[n.range.clone()], id, vault, home)
            .map_err(|e| ExportError::Variable(format!("front matter: {e}")))?;
        files.extend(named);
        // Links are never in front matter, so the edits left it in place.
        out.replace_range(n.range.clone(), &block);
    }
    files.sort();
    files.dedup();
    Ok((out, files))
}

/// YAML for note `id` with its variables expanded, and the vault files its
/// values name. Quarto reads a path relative to the staged note, which sits
/// at its id, so `${VAULT}` is the way from there to the root.
fn expand_yaml(
    yaml: &str,
    id: &str,
    vault: &Vault,
    home: Option<&str>,
) -> Result<(String, Vec<String>), String> {
    let depth = id.matches('/').count();
    let root = if depth == 0 {
        ".".to_owned()
    } else {
        vec![".."; depth].join("/")
    };
    let yaml = expand(yaml, &root, home)?;
    let files = front::scalars(&yaml)
        .iter()
        .filter(|v| !v.starts_with('/'))
        .filter_map(|v| relative_path(id, v))
        .filter(|p| vault.root().join(p).is_file())
        .collect();
    Ok((yaml, files))
}

/// Front matter `block` with `${VAULT}` as `root`, the vault root relative
/// to the staged note, and `${HOME}` as `home`. Any other `${name}` is an
/// error naming it, so a misspelling fails rather than reaching Quarto; other
/// environment variables are not read, since a synced note could put one into
/// a shared document. A `${` not followed by a name, as in `${}^{14}C$`, stays.
fn expand(block: &str, root: &str, home: Option<&str>) -> Result<String, String> {
    let mut out = String::with_capacity(block.len());
    let mut rest = block;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let name = after.find('}').map(|end| &after[..end]).filter(|n| {
            n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        let Some(name) = name else {
            out.push_str("${");
            rest = after;
            continue;
        };
        out.push_str(match (name, home) {
            ("VAULT", _) => root,
            ("HOME", Some(home)) => home,
            ("HOME", None) => return Err("${HOME}: no home folder is set".into()),
            _ => {
                return Err(format!(
                    "${{{name}}}: only ${{VAULT}} and ${{HOME}} are expanded"
                ));
            }
        });
        rest = &after[name.len() + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Typst refuses files outside its root, which is the note's folder unless a project
/// file puts it here; `../img/a.png` would fail in a PDF.
const PROJECT: &str = "project:\n  type: default\n";

/// Render `staged` to `format`, running its code if `execute`, and move the
/// output to `<out>/<id>.<ext>`. Setting `cancel` stops Quarto.
pub fn render(
    staged: &Staged,
    format: Format,
    execute: bool,
    cancel: &AtomicBool,
) -> Result<PathBuf, ExportError> {
    let quarto = find_quarto().ok_or(ExportError::NoQuarto)?;
    let cwd = staged.input.parent().unwrap_or(&staged.dir);
    let output = staged.output(format);
    let defaults = staged.write_inputs(execute)?;
    staged.write_project(PROJECT)?;
    let mut cmd = Command::new(quarto);
    cmd.current_dir(cwd)
        .arg("render")
        // `./` so Quarto does not read a name starting with `-` as an option.
        .arg(Path::new(".").join(staged.input.file_name().unwrap_or_default()))
        .args(["--to", format.to(), "--output", &output]);
    if format.embeds() {
        cmd.arg("--embed-resources");
    }
    if execute {
        cmd.arg("--execute")
            .arg("--execute-dir")
            .arg(&staged.folder);
    }
    if staged.defaults.is_some() {
        // A note's own front matter wins over these.
        cmd.arg("--metadata-file").arg(&defaults);
    }
    if let Some(path) = search_path() {
        cmd.env("PATH", path);
    }
    let timeout = if execute { RUN_TIMEOUT } else { TIMEOUT };
    run(cmd, &staged.dir.join("quarto.log"), timeout, cancel)?;
    let from = cwd.join(&output);
    let to = staged.out.with_added_extension(format.ext());
    let parent = to.parent().unwrap_or(&staged.dir);
    fs::create_dir_all(parent).map_err(|e| ExportError::Io(parent.to_owned(), e))?;
    // The temporary folder may be on another file system.
    if fs::rename(&from, &to).is_err() {
        fs::copy(&from, &to).map_err(|e| ExportError::Io(from, e))?;
    }
    Ok(to)
}

/// The request body for a compute service's `/v1/render`: the staged folder, plain, as
/// JSON with base64 file contents, and what to render it to.
pub fn bundle(staged: &Staged, format: Format) -> Result<String, ExportError> {
    let defaults = staged.write_inputs(false)?;
    staged.write_project(PROJECT)?;
    let rel = |p: &Path| {
        p.strip_prefix(&staged.dir)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut files = serde_json::Map::new();
    for path in staged.files()? {
        let bytes = fs::read(&path).map_err(|e| ExportError::Io(path.clone(), e))?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        files.insert(rel(&path), encoded.into());
    }
    Ok(serde_json::json!({
        "input": rel(&staged.input),
        "to": format.to(),
        "output": staged.output(format),
        "embed_resources": format.embeds(),
        "metadata_file": staged.defaults.as_ref().map(|_| rel(&defaults)),
        "files": files,
    })
    .to_string())
}

/// Write a file a compute service rendered to `<out>/<id>.<ext>`.
pub fn save(staged: &Staged, format: Format, bytes: &[u8]) -> Result<PathBuf, ExportError> {
    let to = staged.out.with_added_extension(format.ext());
    crate::attach::write_bytes(&to, bytes).map_err(|e| ExportError::Io(to.clone(), e))?;
    Ok(to)
}

/// Whether `render_q2` may take a plain export of `staged` to `format`: HTML or
/// Reveal.js, with no `project:` key in the vault's defaults, which become the
/// staged project file.
pub fn q2_renders(staged: &Staged, format: Format) -> bool {
    let defaults = staged.defaults.as_deref().unwrap_or("");
    format.embeds() && !defaults.lines().any(|l| l.starts_with("project:"))
}

/// Render a plain export of `staged` with a `q2` process into `<out>/<id>_<format>/`.
/// Returns the HTML file. q2 cannot embed resources, so scripts and linked files sit
/// beside it. If q2's parser rejects lone quotes, they are escaped and it runs again.
pub fn render_q2(
    staged: &Staged,
    format: Format,
    cancel: &AtomicBool,
) -> Result<PathBuf, ExportError> {
    let q2 = find_program("q2").ok_or(ExportError::NoQuarto)?;
    staged.write_q2_inputs()?;
    let io = |p: &Path| {
        let p = p.to_owned();
        move |e| ExportError::Io(p, e)
    };
    // Absolute: q2 reads a relative folder from the staged project, removed on drop.
    let out = PathBuf::from(format!("{}_{}", staged.out.display(), format.to()));
    let out = std::path::absolute(&out).map_err(io(&out))?;
    match fs::remove_dir_all(&out) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(ExportError::Io(out, e)),
        _ => {}
    }
    fs::create_dir_all(&out).map_err(io(&out))?;
    escape_q2_quotes(staged, &q2, cancel)?;
    let mut cmd = q2_render(&q2, staged, format);
    cmd.arg("--output-dir").arg(&out);
    let log = staged.dir.join("q2.log");
    if run_logged(cmd, &log, TIMEOUT, cancel)?.success() {
        // q2 keeps the note's folder under the output folder.
        let id = staged
            .input
            .strip_prefix(&staged.dir)
            .unwrap_or(&staged.input);
        return Ok(out.join(id).with_extension(format.ext()));
    }
    let errors = q2_errors(&fs::read_to_string(&log).map_err(io(&log))?);
    let text = fs::read_to_string(&staged.input).map_err(io(&staged.input))?;
    // The staged note's line numbers are not the note's: quote the line.
    let shown: Vec<_> = errors
        .iter()
        .map(
            |e| match e.at.and_then(|(l, _)| text.lines().nth(l.checked_sub(1)?)) {
                Some(line) => format!("{}, in \"{}\"", e.message, line.trim()),
                None => e.message.clone(),
            },
        )
        .collect();
    Err(ExportError::Q2(shown.join("\n")))
}

/// `q2 render` of the staged note to `format`, running no code, with errors as JSON.
fn q2_render(q2: &Path, staged: &Staged, format: Format) -> Command {
    let mut cmd = Command::new(q2);
    // `./` so q2 does not read a name starting with `-` as an option.
    cmd.current_dir(staged.input.parent().unwrap_or(&staged.dir))
        .arg("render")
        .arg(Path::new(".").join(staged.input.file_name().unwrap_or_default()))
        .args(["--to", format.to(), "--no-execute", "--json-errors"]);
    if let Some(path) = search_path() {
        cmd.env("PATH", path);
    }
    cmd
}

/// Escape the lone quotes q2's parser rejects in the staged note (`escape_quotes`), which
/// a dry run of `q2 render` finds, in about 20 ms. Other errors are left for the render.
fn escape_q2_quotes(staged: &Staged, q2: &Path, cancel: &AtomicBool) -> Result<(), ExportError> {
    let mut cmd = q2_render(q2, staged, Format::Html);
    cmd.arg("--dry-run");
    // Removed once read: a preview copies every staged file.
    let log = staged.dir.join("q2-check.log");
    let ok = run_logged(cmd, &log, TIMEOUT, cancel)?.success();
    let found = fs::read_to_string(&log);
    let _ = fs::remove_file(&log);
    if ok {
        return Ok(());
    }
    let errors = q2_errors(&found.map_err(|e| ExportError::Io(log, e))?);
    let io = |e| ExportError::Io(staged.input.clone(), e);
    let text = fs::read_to_string(&staged.input).map_err(io)?;
    match escape_quotes(&text, &errors) {
        Some(fixed) => fs::write(&staged.input, fixed).map_err(io),
        None => Ok(()),
    }
}

/// An error from `q2 render --json-errors`, at a 1-based line and character column.
#[derive(Debug, PartialEq)]
struct Q2Error {
    message: String,
    at: Option<(usize, usize)>,
    /// Where its details point, such as Q-2-11's opening quote.
    details: Vec<(usize, usize)>,
}

/// The errors in a `q2 render --json-errors` log: one JSON object per line, holding a
/// diagnostic or a `diagnostics` list. Warnings and lines that are not JSON are skipped.
fn q2_errors(log: &str) -> Vec<Q2Error> {
    let place = |v: &serde_json::Value| {
        Some((
            v["start_line"].as_u64()? as usize,
            v["start_column"].as_u64()? as usize,
        ))
    };
    let mut out = Vec::new();
    for line in log.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let list = match v["diagnostics"].as_array() {
            Some(list) => list.clone(),
            None => vec![v],
        };
        for d in list.iter().filter(|d| d["kind"] == "error") {
            let title = d["title"].as_str().unwrap_or("error");
            let message = match d["code"].as_str() {
                Some(code) => format!("[{code}] {title}"),
                None => title.to_owned(),
            };
            let details = d["details"].as_array().into_iter().flatten();
            out.push(Q2Error {
                message,
                at: place(d),
                details: details.filter_map(place).collect(),
            });
        }
    }
    out
}

/// `text` with each lone `"` that `errors` point at escaped as `\"`, or `None` if they
/// point at none. Pandoc reads a lone `"` as a literal one, q2 as an unclosed quote; an
/// inch mark (`5"`) is the usual case. The quote is at a detail's place (Q-2-11's
/// opening quote), or just before the error's own (a table cell's parse error).
/// Columns count characters.
fn escape_quotes(text: &str, errors: &[Q2Error]) -> Option<String> {
    let lines: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    // The byte at 1-based `line` and character `column`.
    let offset = |(line, column): (usize, usize)| {
        let start = *lines.get(line.checked_sub(1)?)?;
        let (i, _) = text[start..].char_indices().nth(column.checked_sub(1)?)?;
        Some(start + i)
    };
    let bytes = text.as_bytes();
    let is_quote = |o: usize| bytes.get(o) == Some(&b'"') && (o == 0 || bytes[o - 1] != b'\\');
    let mut quotes: Vec<usize> = errors
        .iter()
        .flat_map(|e| {
            let at = e.at.and_then(offset).and_then(|o| o.checked_sub(1));
            at.into_iter()
                .chain(e.details.iter().filter_map(|&p| offset(p)))
        })
        .filter(|&o| is_quote(o))
        .collect();
    if quotes.is_empty() {
        return None;
    }
    quotes.sort_unstable();
    quotes.dedup();
    let mut out = text.to_owned();
    for o in quotes.into_iter().rev() {
        out.insert(o, '\\');
    }
    Some(out)
}

impl Staged {
    /// Write the plain staged note, and a project file for q2 holding the vault defaults.
    fn write_q2_inputs(&self) -> Result<(), ExportError> {
        self.write_inputs(false)?;
        // Without `quarto-required`, q2 warns that the project may be Quarto 1's;
        // Quarto 1 refuses this line, so only q2's project file has it.
        let mut project = format!("{PROJECT}quarto-required: \"^2\"\n");
        if let Some(yaml) = &self.defaults {
            // Project metadata, as `--metadata-file` is: the note's front matter wins.
            project += &without_engines(yaml);
        }
        self.write_project(&project)
    }

    /// Every file in the staging folder.
    fn files(&self) -> Result<Vec<PathBuf>, ExportError> {
        let mut files = Vec::new();
        let mut dirs = vec![self.dir.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(&dir).map_err(|e| ExportError::Io(dir.clone(), e))? {
                let path = entry.map_err(|e| ExportError::Io(dir.clone(), e))?.path();
                if path.is_dir() {
                    dirs.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        Ok(files)
    }

    /// Write the staged project file, `_quarto.yml`.
    fn write_project(&self, yaml: &str) -> Result<(), ExportError> {
        let path = self.dir.join("_quarto.yml");
        fs::write(&path, yaml).map_err(|e| ExportError::Io(path, e))
    }

    /// The output's file name, beside the staged note, not taken by a staged file.
    /// Not the note's name: Quarto reads a leading `-` as options, and the compute
    /// stub refuses spaces.
    fn output(&self, format: Format) -> String {
        let dir = self.input.parent().unwrap_or(&self.dir);
        let ext = format.ext();
        (0..)
            .map(|n| match n {
                0 => format!("katib-output.{ext}"),
                n => format!("katib-output-{n}.{ext}"),
            })
            .find(|name| !dir.join(name).exists())
            .unwrap_or_default()
    }

    /// Write the staged note, plain unless `execute`, and the vault's Quarto defaults.
    /// Returns where the defaults go.
    fn write_inputs(&self, execute: bool) -> Result<PathBuf, ExportError> {
        let text = if execute {
            self.text.clone()
        } else {
            plain(&self.text)
        };
        fs::write(&self.input, text).map_err(|e| ExportError::Io(self.input.clone(), e))?;
        let defaults = self.dir.join(DEFAULTS);
        if let Some(yaml) = &self.defaults {
            // Here too an engine key starts its engine, whatever the note says.
            let yaml = if execute {
                yaml.clone()
            } else {
                without_engines(yaml)
            };
            fs::write(&defaults, yaml).map_err(|e| ExportError::Io(defaults.clone(), e))?;
        }
        Ok(defaults)
    }

    /// Put `record`'s outputs in the staged note, as live mode shows them: each cell by its
    /// options, so `include: false` drops it and `echo: false` leaves only its outputs.
    /// Refused if a shown cell that runs has no output yet, since the export would lack it.
    pub fn with_outputs(&mut self, vault: &Vault, record: &Record) -> Result<(), ExportError> {
        let mut text = self.text.clone();
        for cell in compute::note_cells(&self.text).iter().rev() {
            let o = cell.options;
            let mut parts = Vec::new();
            if o.include && o.echo {
                parts.push(self.text[cell.range.clone()].to_owned());
            }
            if o.include && o.output && cell.executes() {
                let Some(outputs) = record.outputs(&cell.code, cell.occurrence) else {
                    return Err(ExportError::Compute(
                        "The cell results are not ready; export again when the status bar no \
                         longer says \"running cells\"."
                            .into(),
                    ));
                };
                parts.push(self.outputs_markdown(vault, outputs)?);
            }
            parts.retain(|p| !p.is_empty());
            text.replace_range(cell.range.clone(), &parts.join("\n\n"));
        }
        self.text = text;
        Ok(())
    }

    /// Outputs as markdown; images are copied beside the staged note.
    fn outputs_markdown(&self, vault: &Vault, outputs: &[Output]) -> Result<String, ExportError> {
        let folder = self.input.parent().unwrap_or(&self.dir);
        let fenced = |text: &str| {
            let fence = if text.contains("```") { "~~~~" } else { "```" };
            format!("{fence}\n{}\n{fence}", text.trim_end())
        };
        let mut parts = Vec::new();
        for output in outputs {
            parts.push(match output {
                Output::Markdown(m) => m.trim_end().to_owned(),
                Output::Image(path) => {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    let from = vault.root().join(path.trim_start_matches('/'));
                    let to = folder.join("_katib").join(name);
                    fs::create_dir_all(to.parent().unwrap_or(folder))
                        .map_err(|e| ExportError::Io(to.clone(), e))?;
                    fs::copy(&from, &to).map_err(|e| ExportError::Io(from.clone(), e))?;
                    format!("![](_katib/{name})")
                }
                Output::Text(t) => fenced(t),
                Output::Error(e) => fenced(&format!("Error: {e}")),
            });
        }
        Ok(parts.join("\n\n"))
    }
}

/// `text` with front matter that makes Quarto run none of its code.
fn plain(text: &str) -> String {
    let text = front::set(text, "jupyter", None);
    let text = front::set(&text, "knitr", None);
    front::set(&text, "engine", Some("markdown"))
}

/// YAML without the keys that start an engine: `engine`, `jupyter`, `knitr`.
fn without_engines(yaml: &str) -> String {
    let mut text = format!("---\n{yaml}\n---\n");
    for key in ["engine", "jupyter", "knitr"] {
        text = front::set(&text, key, None);
    }
    let inner = text.strip_prefix("---\n").unwrap_or(&text);
    inner
        .rsplit_once("---\n")
        .map_or("", |(yaml, _)| yaml)
        .trim_end()
        .to_owned()
        + "\n"
}

/// Run `cmd` with its output in `log`, killing it on `cancel` or after `timeout`.
fn run(
    cmd: Command,
    log: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<(), ExportError> {
    if run_logged(cmd, log, timeout, cancel)?.success() {
        Ok(())
    } else {
        Err(ExportError::Failed(log_error(
            &fs::read_to_string(log).unwrap_or_default(),
        )))
    }
}

/// `run`, returning how `cmd` exited.
fn run_logged(
    mut cmd: Command,
    log: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<ExitStatus, ExportError> {
    let io = |e| ExportError::Io(log.to_owned(), e);
    let file = fs::File::create(log).map_err(io)?;
    cmd.stdin(Stdio::null())
        .stdout(file.try_clone().map_err(io)?)
        .stderr(file);
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => ExportError::NoQuarto,
        _ => io(e),
    })?;
    let start = Instant::now();
    let status: ExitStatus = loop {
        if let Some(status) = child.try_wait().map_err(io)? {
            break status;
        }
        let stop = if cancel.load(Ordering::Relaxed) {
            Some(ExportError::Cancelled)
        } else if start.elapsed() > timeout {
            Some(ExportError::TimedOut(timeout))
        } else {
            None
        };
        if let Some(e) = stop {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Ok(status)
}

/// The lines of Quarto's log worth showing: from its first `ERROR`, else the
/// last few, without colour codes or the stack trace.
fn log_error(log: &str) -> String {
    let lines: Vec<String> = log
        .lines()
        .map(strip_ansi)
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with("at "))
        .collect();
    let from = lines
        .iter()
        .position(|l| l.contains("ERROR"))
        .unwrap_or(lines.len().saturating_sub(5));
    let end = lines.len().min(from + 5);
    lines[from..end]
        .iter()
        .take_while(|l| !l.starts_with("Stack trace"))
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // CSI: `ESC [`, parameters, then a final letter.
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Where an app started from the macOS Finder looks for programs: its PATH
/// lacks the Homebrew and `/usr/local` folders that Quarto, R and Python use.
const EXTRA_PATH: [&str; 3] = [
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/Applications/quarto/bin",
];

/// PATH with `EXTRA_PATH` and `~/.local/bin` appended, or `None` to leave it as it is.
fn search_path() -> Option<std::ffi::OsString> {
    if cfg!(windows) {
        return None;
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    // q2's installer puts it in `~/.local/bin`.
    let local = std::env::home_dir().map(|h| h.join(".local/bin"));
    for extra in EXTRA_PATH.map(PathBuf::from).into_iter().chain(local) {
        if !dirs.contains(&extra) {
            dirs.push(extra);
        }
    }
    std::env::join_paths(dirs).ok()
}

/// The `quarto` program on PATH or in `EXTRA_PATH`.
pub fn find_quarto() -> Option<PathBuf> {
    find_program("quarto")
}

/// Program `name` on PATH or in `EXTRA_PATH`.
pub fn find_program(name: &str) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let path = search_path().or_else(|| std::env::var_os("PATH"))?;
    std::env::split_paths(&path)
        .map(|d| d.join(&name))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;

    fn setup(name: &str, files: &[(&str, &str)]) -> (TempDir, Vault, Index) {
        let dir = TempDir::new(name);
        for (p, t) in files {
            dir.write(p, t);
        }
        let vault = Vault::open(&dir.0).unwrap();
        let mut index = Index::open(&vault).unwrap();
        index.sync(&vault).unwrap();
        (dir, vault, index)
    }

    #[test]
    fn links_to_notes_become_labels_and_files_are_kept() {
        let (_d, vault, index) = setup(
            "export-prepare",
            &[
                ("other.md", "# Other\n"),
                ("p/README.md", ""),
                ("img/a.png", "png"),
                ("n/refs.bib", ""),
                ("style/a.css", ""),
                (
                    "n/note.md",
                    "---\ntitle: N\nbibliography: refs.bib\ncss: [\"../style/a.css\", gone.css]\n---\n\
                     [[other]] [[other|the other]] [[#My Heading]] [[gone]]\n\
                     [md](../other.md) [**dir**](../p/) [none](../none.md) [up](#top)\n\
                     ![pic](../img/a.png) [again](../img/a.png) <https://x.org>\n\
                     | a |\n|-|\n| [[other\\|cell]] |\n\
                     `[[code]]`\n",
                ),
            ],
        );
        let text = fs::read_to_string(vault.root().join("n/note.md")).unwrap();
        let (out, files) = prepare(&text, "n/note", &vault, &index, None).unwrap();
        assert_eq!(
            out,
            "---\ntitle: N\nbibliography: refs.bib\ncss: [\"../style/a.css\", gone.css]\n---\n\
             other the other [#My Heading](#my-heading) gone\n\
             md **dir** none [up](#top)\n\
             ![pic](../img/a.png) [again](../img/a.png) <https://x.org>\n\
             | a |\n|-|\n| cell |\n\
             `[[code]]`\n"
        );
        assert_eq!(files, ["img/a.png", "n/refs.bib", "style/a.css"]);
    }

    #[test]
    fn a_staged_note_sits_beside_its_files_and_is_removed_on_drop() {
        let (_d, vault, index) = setup(
            "export-stage",
            &[("img/a.png", "png"), ("n/note.md", "![x](../img/a.png)\n")],
        );
        let staged = stage(&vault, &index, "n/note").unwrap();
        assert_eq!(staged.input, staged.dir.join("n/note.qmd"));
        assert_eq!(staged.text, "![x](../img/a.png)\n");
        assert_eq!(fs::read(staged.dir.join("img/a.png")).unwrap(), b"png");
        assert_eq!(staged.folder, vault.root().join("n"));
        let dir = staged.dir.clone();
        drop(staged);
        assert!(!dir.exists());
    }

    /// A record whose cells hold `outputs`, as a service's response would.
    fn record(vault: &Vault, cells: &[(&str, serde_json::Value)]) -> Record {
        let cells: Vec<_> = cells
            .iter()
            .map(|(code, outputs)| serde_json::json!({"cell_type": "code", "source": code, "outputs": outputs}))
            .collect();
        compute::read_record(vault, &serde_json::json!({ "cells": cells }).to_string()).unwrap()
    }

    const BOARD: &str = "# Board\n\n```{python}\n#| include: false\nfrom acme import company\n```\n\n```{python}\n#| echo: false\ncompany.pl(year=2026)\n```\n\n```{python}\nprint(1)\n```\n\nEnd.\n";

    #[test]
    fn an_export_shows_the_outputs_live_mode_shows() {
        let (_d, vault, index) = setup("export-outputs", &[("n/board.md", BOARD)]);
        let png = base64::engine::general_purpose::STANDARD.encode(b"PNG");
        let r = record(
            &vault,
            &[
                (
                    "#| include: false\nfrom acme import company\n",
                    serde_json::json!([]),
                ),
                (
                    "#| echo: false\ncompany.pl(year=2026)\n",
                    serde_json::json!([
                        {"output_type": "execute_result", "data": {"text/markdown": "| a |\n|---|\n| 1 |\n"}},
                        {"output_type": "display_data", "data": {"image/png": png}},
                    ]),
                ),
                (
                    "print(1)\n",
                    serde_json::json!([{"output_type": "stream", "text": "1\n"}]),
                ),
            ],
        );
        let mut staged = stage(&vault, &index, "n/board").unwrap();
        staged.with_outputs(&vault, &r).unwrap();
        let image = r
            .outputs("#| echo: false\ncompany.pl(year=2026)\n", 0)
            .unwrap()[1]
            .clone();
        let Output::Image(path) = image else {
            panic!("an image")
        };
        let name = path.rsplit('/').next().unwrap();
        assert_eq!(
            staged.text,
            format!(
                "# Board\n\n\n\n| a |\n|---|\n| 1 |\n\n![](_katib/{name})\n\n```{{python}}\nprint(1)\n```\n\n```\n1\n```\n\nEnd.\n"
            )
        );
        assert_eq!(
            fs::read(staged.dir.join("n/_katib").join(name)).unwrap(),
            b"PNG"
        );
    }

    #[test]
    fn an_export_waits_for_cell_results() {
        let (_d, vault, index) = setup("export-not-ready", &[("board.md", BOARD)]);
        let stale = record(
            &vault,
            &[("company.pl(year=2025)\n", serde_json::json!([]))],
        );
        let mut staged = stage(&vault, &index, "board").unwrap();
        let err = staged.with_outputs(&vault, &stale).unwrap_err();
        assert!(err.to_string().contains("not ready"), "{err}");
        assert_eq!(staged.text, BOARD);
    }

    #[test]
    fn a_bundle_holds_the_plain_note_and_its_files() {
        let (_d, vault, index) = setup(
            "export-bundle",
            &[
                ("img/a.png", "png"),
                ("n/note.md", "![x](../img/a.png)\n"),
                (".katib/quarto.yml", "lang: de\njupyter: python3\n"),
            ],
        );
        let staged = stage(&vault, &index, "n/note").unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&bundle(&staged, Format::Pptx).unwrap()).unwrap();
        assert_eq!(v["input"], "n/note.qmd");
        assert_eq!(
            (v["to"].as_str(), v["output"].as_str()),
            (Some("pptx"), Some("katib-output.pptx"))
        );
        assert_eq!(v["embed_resources"], false);
        assert_eq!(v["metadata_file"], DEFAULTS);
        let file = |p: &str| {
            let b64 = v["files"][p]
                .as_str()
                .unwrap_or_else(|| panic!("{p} in {}", v["files"]));
            String::from_utf8(
                base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(file("img/a.png"), "png");
        assert!(file("n/note.qmd").starts_with("---\nengine: markdown\n---\n"));
        assert!(!file(DEFAULTS).contains("jupyter"));
        assert!(v["files"]["_quarto.yml"].is_string());
        let saved = save(&staged, Format::Pptx, b"PK").unwrap();
        assert_eq!(saved, vault.root().join(".katib/out/n/note.pptx"));
        assert_eq!(fs::read(saved).unwrap(), b"PK");
    }

    #[test]
    fn the_output_name_skips_a_staged_file_of_that_name() {
        let (_d, vault, index) = setup(
            "export-output-name",
            &[
                (
                    "n/note.md",
                    "[a](katib-output.pptx) [b](katib-output-1.pptx)\n",
                ),
                ("n/katib-output.pptx", "a"),
                ("n/katib-output-1.pptx", "b"),
            ],
        );
        let staged = stage(&vault, &index, "n/note").unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&bundle(&staged, Format::Pptx).unwrap()).unwrap();
        assert_eq!(v["output"], "katib-output-2.pptx");
        assert!(
            v["files"]["n/katib-output.pptx"].is_string(),
            "{}",
            v["files"]
        );
        assert_eq!(
            v["output"].as_str(),
            Some(staged.output(Format::Pptx).as_str())
        );
        assert_eq!(staged.output(Format::Docx), "katib-output.docx");
    }

    #[test]
    fn a_plain_export_names_the_markdown_engine_and_no_other() {
        assert_eq!(plain("# A\n"), "---\nengine: markdown\n---\n# A\n");
        assert_eq!(
            plain(
                "---\ntitle: T\nengine: knitr\njupyter:\n  kernelspec:\n    name: p\nknitr:\n  opts_chunk: {}\n---\nx\n"
            ),
            "---\ntitle: T\nengine: markdown\n---\nx\n"
        );
    }

    #[test]
    fn front_matter_variables_name_the_vault_and_home_and_nothing_else() {
        let e = |b: &str| expand(b, "..", Some("/home/u"));
        assert_eq!(
            e("doc: ${VAULT}/t/house.docx\ncss: [\"${HOME}/a.css\"]\n").unwrap(),
            "doc: ../t/house.docx\ncss: [\"/home/u/a.css\"]\n"
        );
        assert_eq!(
            e("title: \"${}^{14}C$ and $\\{x\\}$\"\n").unwrap(),
            "title: \"${}^{14}C$ and $\\{x\\}$\"\n"
        );
        assert!(e("doc: ${vualt}/x\n").unwrap_err().contains("${vualt}"));
        assert!(e("doc: ${PATH}\n").is_err());
        // Names are case-sensitive, like the environment's.
        assert!(e("doc: ${vault}\n").is_err());
        assert!(expand("x: ${HOME}\n", ".", None).is_err());
    }

    #[test]
    fn a_vault_file_in_front_matter_is_staged_relative_to_the_note() {
        let fm = "---\nreference-doc: ${VAULT}/templates/house.docx\n\
                  css: [\"${VAULT}/style/a.css\", ${VAULT}/gone.css]\nbin: /usr/bin/env\n---\n${VAULT}\n";
        let (_d, vault, index) = setup(
            "export-vault",
            &[
                ("templates/house.docx", ""),
                ("style/a.css", ""),
                ("n/note.md", fm),
                ("top.md", "---\nx: ${VAULT}/style/a.css\n---\n"),
            ],
        );
        let (out, files) = prepare(fm, "n/note", &vault, &index, None).unwrap();
        assert_eq!(
            out,
            "---\nreference-doc: ../templates/house.docx\n\
             css: [\"../style/a.css\", ../gone.css]\nbin: /usr/bin/env\n---\n${VAULT}\n"
        );
        assert_eq!(files, ["style/a.css", "templates/house.docx"]);
        let top = "---\nx: ${VAULT}/style/a.css\n---\n";
        let (out, files) = prepare(top, "top", &vault, &index, None).unwrap();
        assert_eq!(out, "---\nx: ./style/a.css\n---\n");
        assert_eq!(files, ["style/a.css"]);
    }

    #[test]
    fn vault_defaults_lose_their_engines_in_a_plain_export() {
        assert_eq!(
            without_engines("author: A\njupyter:\n  kernel: p\nengine: knitr\nlang: de\n"),
            "author: A\nlang: de\n"
        );
        assert_eq!(without_engines("engine: knitr\n"), "\n");
    }

    #[test]
    fn vault_defaults_are_staged_with_their_files() {
        let (_d, vault, index) = setup(
            "export-defaults",
            &[
                ("templates/house.docx", ""),
                ("n/note.md", "# N\n"),
                (
                    ".katib/quarto.yml",
                    "format:\n  docx:\n    reference-doc: ${VAULT}/templates/house.docx\n",
                ),
            ],
        );
        let staged = stage(&vault, &index, "n/note").unwrap();
        assert_eq!(
            staged.defaults.as_deref(),
            Some("format:\n  docx:\n    reference-doc: ../templates/house.docx\n")
        );
        assert!(staged.dir.join("templates/house.docx").is_file());
        fs::write(vault.root().join(".katib/quarto.yml"), "x: ${NOPE}\n").unwrap();
        let e = stage(&vault, &index, "n/note").unwrap_err().to_string();
        assert!(e.starts_with(".katib/quarto.yml: ${NOPE}"), "{e}");
    }

    #[test]
    fn the_log_shows_the_error_without_colours_or_stack() {
        let log = "\x1b[31mprocessing\x1b[39m\n\x1b[91mERROR: bad cell\x1b[39m\n\n\
                   Stack trace:\n    at a (x.js:1)\n";
        assert_eq!(log_error(log), "ERROR: bad cell");
        assert_eq!(log_error("a\nb\n"), "a\nb");
    }

    #[cfg(unix)]
    #[test]
    fn a_run_stops_on_cancel_or_timeout_and_reports_failure() {
        let dir = TempDir::new("export-run");
        let log = dir.0.join("log");
        let sh = |script: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            c
        };
        let no = AtomicBool::new(false);
        assert!(run(sh("exit 0"), &log, TIMEOUT, &no).is_ok());
        match run(sh("echo 'ERROR: no' >&2; exit 1"), &log, TIMEOUT, &no) {
            Err(ExportError::Failed(text)) => assert_eq!(text, "ERROR: no"),
            other => panic!("{other:?}"),
        }
        let short = Duration::from_millis(100);
        assert!(matches!(
            run(sh("sleep 5"), &log, short, &no),
            Err(ExportError::TimedOut(_))
        ));
        let yes = AtomicBool::new(true);
        assert!(matches!(
            run(sh("sleep 5"), &log, TIMEOUT, &yes),
            Err(ExportError::Cancelled)
        ));
    }

    /// Runs only where Quarto is installed.
    #[test]
    fn quarto_renders_a_staged_note_and_runs_code_only_when_asked() {
        if find_quarto().is_none() {
            return;
        }
        let (_d, vault, index) = setup(
            "export-quarto",
            &[
                ("n/data.txt", "from the vault\n"),
                (
                    "n/note.md",
                    "# Note\n\nSee [[other]] and @knuth.\n\n![dot](../img/a.svg)\n\n```{r}\ncat(readLines(\"data.txt\"))\n```\n",
                ),
                (
                    "refs.bib",
                    "@book{knuth, author={Knuth, Donald}, title={T}, year={1968}}\n",
                ),
                (".katib/quarto.yml", "bibliography: ${VAULT}/refs.bib\n"),
                (
                    "img/a.svg",
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>",
                ),
            ],
        );
        let no = AtomicBool::new(false);
        let staged = stage(&vault, &index, "n/note").unwrap();
        let out = render(&staged, Format::Gfm, false, &no).unwrap();
        assert_eq!(out, vault.root().join(".katib/out/n/note.md"));
        let text = fs::read_to_string(&out).unwrap();
        assert!(text.contains("See other and Knuth (1968)."), "{text}");
        assert!(!text.contains("from the vault"), "{text}");
        let pdf = render(&staged, Format::Pdf, false, &no).unwrap();
        assert!(fs::read(&pdf).unwrap().starts_with(b"%PDF"));
        // Running needs R with knitr.
        if Command::new("Rscript")
            .args(["-e", "library(knitr)"])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            let out = render(&staged, Format::Gfm, true, &no).unwrap();
            let text = fs::read_to_string(&out).unwrap();
            assert!(text.contains("from the vault"), "{text}");
        }
    }

    /// Runs only where Quarto is installed.
    #[test]
    fn quarto_renders_notes_named_like_options_or_with_spaces() {
        if find_quarto().is_none() {
            return;
        }
        let (_d, vault, index) = setup(
            "export-names",
            &[("n/-draft.md", "dash\n"), ("n/my note.md", "space\n")],
        );
        let no = AtomicBool::new(false);
        for (id, text) in [("n/-draft", "dash"), ("n/my note", "space")] {
            let staged = stage(&vault, &index, id).unwrap();
            let out = render(&staged, Format::Gfm, false, &no).unwrap();
            assert_eq!(out, vault.root().join(format!(".katib/out/{id}.md")));
            assert!(fs::read_to_string(&out).unwrap().contains(text), "{id}");
        }
    }

    #[test]
    fn only_plain_html_and_slides_go_to_q2_and_not_with_a_project_in_the_defaults() {
        let (_d, vault, index) = setup("export-q2-which", &[("a.md", "# A\n")]);
        let a = stage(&vault, &index, "a").unwrap();
        assert!(q2_renders(&a, Format::Html) && q2_renders(&a, Format::Revealjs));
        assert!(!q2_renders(&a, Format::Pdf) && !q2_renders(&a, Format::Docx));
        fs::write(
            vault.root().join(".katib/quarto.yml"),
            "project:\n  type: website\n",
        )
        .unwrap();
        assert!(!q2_renders(
            &stage(&vault, &index, "a").unwrap(),
            Format::Html
        ));
    }

    /// Two lines of `q2 render --json-errors` from q2 2.0.50, shortened: a pass-1
    /// failure holding two errors, and a warning on its own.
    const Q2_LOG: &str = concat!(
        r#"{"error":"...","diagnostics":[{"kind":"error","title":"Unclosed Double Quote","code":"Q-2-11","start_line":1,"start_column":5,"details":[{"kind":"info","start_line":1,"start_column":4}]},{"kind":"error","title":"Parse error","start_line":5,"start_column":5,"details":[]}]}"#,
        "\n",
        r#"{"kind":"warning","title":"no version","code":"Q-5-53","details":[]}"#,
        "\nnot json\n"
    );

    #[test]
    fn q2_errors_are_read_from_its_json_lines_without_warnings() {
        assert_eq!(
            q2_errors(Q2_LOG),
            [
                Q2Error {
                    message: "[Q-2-11] Unclosed Double Quote".into(),
                    at: Some((1, 5)),
                    details: vec![(1, 4)],
                },
                Q2Error {
                    message: "Parse error".into(),
                    at: Some((5, 5)),
                    details: vec![],
                },
            ]
        );
    }

    #[test]
    fn lone_quotes_q2_points_at_are_escaped_by_character_column() {
        let text = "A 5\" panel, \"quoted\".\n\n| Item | Cost |\n|---|---|\n| 7\" screen | 9 |\n";
        assert_eq!(
            escape_quotes(text, &q2_errors(Q2_LOG)).unwrap(),
            "A 5\\\" panel, \"quoted\".\n\n| Item | Cost |\n|---|---|\n| 7\\\" screen | 9 |\n"
        );
        // Columns count characters: the quote is the 6th, at byte 7.
        let wide = Q2Error {
            message: String::new(),
            at: Some((1, 7)),
            details: vec![(1, 6)],
        };
        assert_eq!(
            escape_quotes("\u{dc}n\u{ef} 5\" x.\n", &[wide]).unwrap(),
            "\u{dc}n\u{ef} 5\\\" x.\n"
        );
        // No quote where it points, or out of range: nothing to escape.
        let bold = Q2Error {
            message: String::new(),
            at: Some((1, 3)),
            details: vec![(9, 1)],
        };
        assert_eq!(escape_quotes("A **bold\n", &[bold]), None);
    }

    /// Runs only where q2 is installed.
    #[test]
    fn q2_renders_a_note_with_its_files_and_the_vault_defaults() {
        if find_program("q2").is_none() {
            return;
        }
        let (_d, vault, index) = setup(
            "export-q2",
            &[
                (
                    "n/note.md",
                    "---\ntitle: Mine\n---\n\nSee [[other]].\n\n![dot](../img/a.svg)\n\n\
                     ```{python}\nprint(6 * 7)\n```\n",
                ),
                ("other.md", "# Other\n"),
                (
                    ".katib/quarto.yml",
                    "title: Theirs\nsubtitle: From the vault\n",
                ),
                (
                    "img/a.svg",
                    "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>",
                ),
            ],
        );
        let no = AtomicBool::new(false);
        let staged = stage(&vault, &index, "n/note").unwrap();
        let out = render_q2(&staged, Format::Html, &no).unwrap();
        let dir = vault.root().join(".katib/out/n/note_html");
        assert_eq!(out, dir.join("n/note.html"));
        let html = fs::read_to_string(&out).unwrap();
        for part in ["Mine", "From the vault", "See other.", "print(6 * 7)"] {
            assert!(html.contains(part), "{part}: {html}");
        }
        assert!(!html.contains("Theirs") && !html.contains(">42<"), "{html}");
        assert!(dir.join("img/a.svg").is_file());

        // A second export replaces the first; slides go to their own folder.
        fs::write(dir.join("stale.txt"), "").unwrap();
        render_q2(&staged, Format::Html, &no).unwrap();
        assert!(!dir.join("stale.txt").exists());
        let deck = render_q2(&staged, Format::Revealjs, &no).unwrap();
        assert_eq!(
            deck,
            vault.root().join(".katib/out/n/note_revealjs/n/note.html")
        );
        assert!(fs::read_to_string(&deck).unwrap().contains("reveal"));

        let yes = AtomicBool::new(true);
        assert!(matches!(
            render_q2(&staged, Format::Html, &yes),
            Err(ExportError::Cancelled)
        ));
    }

    /// Runs only where q2 is installed.
    #[test]
    fn q2_writes_to_the_vault_when_the_vault_path_is_relative() {
        if find_program("q2").is_none() {
            return;
        }
        // Relative to the working folder and without `..`, as `katib demo` gives;
        // `target/` is ignored by git.
        let rel = PathBuf::from(format!("target/katib-test-relative-{}", std::process::id()));
        let dir = TempDir(rel.clone());
        dir.write("-n.md", "# N\n");
        let vault = Vault::open(&rel).unwrap();
        let mut index = Index::open(&vault).unwrap();
        index.sync(&vault).unwrap();
        let staged = stage(&vault, &index, "-n").unwrap();
        let out = render_q2(&staged, Format::Html, &AtomicBool::new(false)).unwrap();
        drop(staged);
        assert!(out.is_file(), "{}", out.display());
        assert!(out.is_absolute());
    }

    /// Runs only where q2 is installed.
    #[test]
    fn q2_renders_inch_marks_and_reports_other_errors() {
        if find_program("q2").is_none() {
            return;
        }
        let text = "A 5\" panel, \"quoted\".\n\n| Item | Cost |\n|---|---|\n| 7\" screen | 9 |\n";
        let (_d, vault, index) = setup(
            "export-q2-errors",
            &[("n.md", text), ("bad.md", "A **bold\n")],
        );
        let no = AtomicBool::new(false);
        let staged = stage(&vault, &index, "n").unwrap();
        let html = fs::read_to_string(render_q2(&staged, Format::Html, &no).unwrap()).unwrap();
        for part in ["5&quot; panel", "\u{201c}quoted\u{201d}", "7&quot; screen"] {
            assert!(html.contains(part), "{part}: {html}");
        }
        let staged = stage(&vault, &index, "bad").unwrap();
        match render_q2(&staged, Format::Html, &no) {
            Err(ExportError::Q2(e)) => assert!(e.ends_with(", in \"A **bold\""), "{e}"),
            other => panic!("{other:?}"),
        }
    }
}
