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
//! `render_in_process` renders plain HTML and Reveal.js with q2's `quarto-core`
//! instead of a `quarto` process (docs/dev/q2-integration.md, `q2-core` variant).

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use base64::Engine as _;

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
    /// q2 refused to render in this process; the text is its error.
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
    let defaults = read_defaults(vault, id, home.as_deref())?.map(|(yaml, named)| {
        files.extend(named);
        yaml
    });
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
    // Typst refuses files outside its root, which is the note's folder unless
    // a project file puts it here; `../img/a.png` would fail in a PDF.
    let project = staged.dir.join("_quarto.yml");
    fs::write(&project, "project:\n  type: default\n").map_err(io(&project))?;
    Ok(staged)
}

/// `.katib/quarto.yml` with its variables expanded for note `id`, and the vault files it
/// names; `None` if the vault has none.
pub(crate) fn read_defaults(
    vault: &Vault,
    id: &str,
    home: Option<&str>,
) -> Result<Option<(String, Vec<String>)>, ExportError> {
    let path = vault.katib_dir()?.join(DEFAULTS);
    match fs::read_to_string(&path) {
        Ok(yaml) => expand_yaml(&yaml, id, vault, home)
            .map(Some)
            .map_err(|e| ExportError::Variable(format!(".katib/{DEFAULTS}: {e}"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ExportError::Io(path, e)),
    }
}

/// A new temporary folder, `katib-<what>-...`, readable by this user only.
pub(crate) fn private_dir(what: &str) -> Result<PathBuf, ExportError> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // Not under `.katib/`: Quarto ignores a project file in a hidden folder.
        let dir = std::env::temp_dir().join(format!("katib-{what}-{}-{n}", std::process::id()));
        // A new folder only: in a shared `/tmp` another user could have put a link
        // at that name.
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
pub(crate) fn prepare(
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
    let rel = |p: &Path| {
        p.strip_prefix(&staged.dir)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut files = serde_json::Map::new();
    let mut dirs = vec![staged.dir.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| ExportError::Io(dir.clone(), e))? {
            let path = entry.map_err(|e| ExportError::Io(dir.clone(), e))?.path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let bytes = fs::read(&path).map_err(|e| ExportError::Io(path.clone(), e))?;
                let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
                files.insert(rel(&path), encoded.into());
            }
        }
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

/// Whether `render_in_process` takes a plain export of `staged` to `format`: HTML or
/// Reveal.js, with no Lua filters (a crash in one would end the editor) and no
/// `project:` key in the vault's defaults, which are merged into the staged project.
pub fn in_process(staged: &Staged, format: Format) -> bool {
    let defaults = staged.defaults.as_deref().unwrap_or("");
    format.embeds() && q2_may_render(&staged.text, defaults)
}

/// Whether q2 may render `text` in this process with vault `defaults`: no Lua filters,
/// whose crash would end the editor, and no `project:` key, since the defaults are
/// merged into the project file.
pub(crate) fn q2_may_render(text: &str, defaults: &str) -> bool {
    let front = match md::parse(text).first() {
        Some(md::Node {
            kind: md::Kind::FrontMatter,
            range,
            ..
        }) => &text[range.clone()],
        _ => "",
    };
    let filters = |yaml: &str| yaml.lines().any(|l| l.trim_start().starts_with("filters:"));
    !filters(front) && !filters(defaults) && !defaults.lines().any(|l| l.starts_with("project:"))
}

/// Render `input` to `format` with q2 into `out`, running no code. Linked files are
/// copied there too. Returns the output file.
pub(crate) fn q2_render(input: &Path, format: Format, out: &Path) -> Result<PathBuf, ExportError> {
    let first = q2_render_once(input, format, out);
    let Err(e) = first else { return first };
    // Retry once with the quotes q2's parser rejects escaped; else report the first error.
    let io = |e| ExportError::Io(input.to_owned(), e);
    let Some(fixed) = q2_escape_quotes(&fs::read_to_string(input).map_err(io)?) else {
        return Err(e);
    };
    fs::write(input, fixed).map_err(io)?;
    q2_render_once(input, format, out)
}

fn q2_render_once(input: &Path, format: Format, out: &Path) -> Result<PathBuf, ExportError> {
    use quarto_core::{project::ProjectContext, render_to_file};
    use quarto_system_runtime::{NativeRuntime, SystemRuntime};

    let failed = |e: quarto_core::QuartoError| ExportError::Q2(e.to_string());
    let runtime: std::sync::Arc<dyn SystemRuntime> = std::sync::Arc::new(NativeRuntime::new());
    // Discovered with the output folder, so linked files are copied there.
    let context =
        ProjectContext::discover_with_output_dir(input, runtime.as_ref(), None, Some(out))
            .map_err(failed)?;
    let options = render_to_file::RenderToFileOptions {
        quiet: true,
        execution_policy: quarto_core::engine::ExecutionPolicy::None,
        ..Default::default()
    };
    render_to_file::render_document_to_file(
        input,
        format.to(),
        &options,
        Some(&context),
        runtime,
        None,
        None,
        Some(format.to()),
    )
    .map(|r| r.output_path)
    .map_err(failed)
}

/// `text` with each `"` that q2's parser rejects escaped as `\"`, or `None` if it rejects
/// none. Pandoc reads a lone `"` as a literal one, q2 as an unclosed quote (Q-2-11 in
/// prose, a bare parse error in a table cell); an inch mark (`5"`) is the usual case.
pub(crate) fn q2_escape_quotes(text: &str) -> Option<String> {
    let mut text = text.to_owned();
    let mut changed = false;
    // Each round fixes what the parser reports; a fix can expose a later error.
    for _ in 0..16 {
        let Err(diagnostics) =
            pampa::readers::qmd::read(text.as_bytes(), false, "", &mut std::io::sink(), true, None)
        else {
            break;
        };
        let bytes = text.as_bytes();
        let is_quote = |o: usize| bytes.get(o) == Some(&b'"') && (o == 0 || bytes[o - 1] != b'\\');
        // The quote is at a detail's location (Q-2-11's opening quote), or just before
        // the error's own location.
        let mut quotes: Vec<usize> = diagnostics
            .iter()
            .flat_map(|d| {
                let main = d
                    .location
                    .as_ref()
                    .and_then(|l| l.start_offset().checked_sub(1));
                let details = d
                    .details
                    .iter()
                    .filter_map(|x| Some(x.location.as_ref()?.start_offset()));
                main.into_iter().chain(details)
            })
            .filter(|&o| is_quote(o))
            .collect();
        if quotes.is_empty() {
            break;
        }
        quotes.sort_unstable();
        quotes.dedup();
        for o in quotes.into_iter().rev() {
            text.insert(o, '\\');
        }
        changed = true;
    }
    changed.then_some(text)
}

/// Render a plain export of `staged` with q2's `quarto-core`, in this process, into
/// `<out>/<id>_<format>/`. Returns the HTML file. q2 cannot embed resources, so
/// scripts and linked files sit beside it. `cancel` is read only once the render ends.
pub fn render_in_process(
    staged: &Staged,
    format: Format,
    cancel: &AtomicBool,
) -> Result<PathBuf, ExportError> {
    staged.write_inputs(false)?;
    let project = staged.dir.join("_quarto.yml");
    let io = |p: &Path| {
        let p = p.to_owned();
        move |e| ExportError::Io(p, e)
    };
    if let Some(yaml) = &staged.defaults {
        // Project metadata, as `--metadata-file` is: the note's front matter wins.
        let text = format!("project:\n  type: default\n{}", without_engines(yaml));
        fs::write(&project, text).map_err(io(&project))?;
    }
    // Absolute: q2 reads a relative output folder from the staged project, which is
    // removed on drop. A vault opened as `demo` gives a relative one.
    let out = PathBuf::from(format!("{}_{}", staged.out.display(), format.to()));
    let out = std::path::absolute(&out).map_err(|e| ExportError::Io(out.clone(), e))?;
    match fs::remove_dir_all(&out) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(ExportError::Io(out, e)),
        _ => {}
    }
    fs::create_dir_all(&out).map_err(io(&out))?;
    let output = q2_render(&staged.input, format, &out)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(ExportError::Cancelled);
    }
    Ok(output)
}

impl Staged {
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
                // Raw HTML: HTML formats draw it; others take what their writer keeps.
                Output::Html { html: h, .. } => {
                    let fence = if h.contains("```") { "~~~~" } else { "```" };
                    format!("{fence}{{=html}}\n{}\n{fence}", h.trim_end())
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
pub(crate) fn without_engines(yaml: &str) -> String {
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
    mut cmd: Command,
    log: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<(), ExportError> {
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
    if status.success() {
        Ok(())
    } else {
        Err(ExportError::Failed(log_error(
            &fs::read_to_string(log).unwrap_or_default(),
        )))
    }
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

/// PATH with `EXTRA_PATH` appended, or `None` to leave it as it is.
fn search_path() -> Option<std::ffi::OsString> {
    if cfg!(windows) {
        return None;
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for extra in EXTRA_PATH {
        if !dirs.iter().any(|d| d == Path::new(extra)) {
            dirs.push(extra.into());
        }
    }
    std::env::join_paths(dirs).ok()
}

/// The `quarto` program on PATH or in `EXTRA_PATH`.
pub fn find_quarto() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "quarto.exe"
    } else {
        "quarto"
    };
    let path = search_path().or_else(|| std::env::var_os("PATH"))?;
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

/// Make the page at `html` reload itself once a later call gives a new `version`. The page
/// loads `<name>.reload.js` beside it each second, since a browser lets a `file://` page
/// load a script but not fetch a file; that script reloads it when the versions differ.
pub fn reload_on_change(html: &Path, version: u64) -> Result<(), ExportError> {
    let io = |p: &Path| {
        let p = p.to_owned();
        move |e| ExportError::Io(p, e)
    };
    let name = html.file_name().unwrap_or_default().to_string_lossy();
    let script = html.with_file_name(format!("{name}.reload.js"));
    let page = fs::read_to_string(html).map_err(io(html))?;
    let watch = format!(
        "<script>(function () {{\n\
         window.katibReload = function (v) {{ if (v !== {version}) location.reload(); }};\n\
         setInterval(function () {{\n\
           var s = document.createElement(\"script\");\n\
           s.src = {src:?} + \"?\" + Date.now();\n\
           s.onload = s.onerror = function () {{ s.remove(); }};\n\
           document.head.appendChild(s);\n\
         }}, 1000);\n\
         }})();</script>\n",
        src = format!("{name}.reload.js"),
    );
    let page = match page.rfind("</body>") {
        Some(at) => format!("{}{watch}{}", &page[..at], &page[at..]),
        None => page + &watch,
    };
    fs::write(html, page).map_err(io(html))?;
    fs::write(&script, format!("katibReload({version});\n")).map_err(io(&script))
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
                    serde_json::json!([
                        {"output_type": "stream", "text": "1\n"},
                        {"output_type": "display_data", "data": {"text/html": "<table><tr><td>1</td></tr></table>\n", "text/plain": "T"}},
                    ]),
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
                "# Board\n\n\n\n| a |\n|---|\n| 1 |\n\n![](_katib/{name})\n\n```{{python}}\nprint(1)\n```\n\n```\n1\n```\n\n```{{=html}}\n<table><tr><td>1</td></tr></table>\n```\n\nEnd.\n"
            )
        );
        assert_eq!(
            fs::read(staged.dir.join("n/_katib").join(name)).unwrap(),
            b"PNG"
        );
    }

    #[test]
    fn a_preview_reloads_when_its_version_changes() {
        let dir = TempDir::new("export-reload");
        dir.write("n/note.html", "<html><body><p>Hi</p></body></html>");
        let page = dir.0.join("n/note.html");
        reload_on_change(&page, 7).unwrap();
        let html = fs::read_to_string(&page).unwrap();
        assert!(html.starts_with("<html><body><p>Hi</p><script>"), "{html}");
        assert!(html.ends_with("</script>\n</body></html>"), "{html}");
        assert!(html.contains("if (v !== 7) location.reload()"), "{html}");
        assert!(
            html.contains("s.src = \"note.html.reload.js\" + \"?\""),
            "{html}"
        );
        let script = dir.0.join("n/note.html.reload.js");
        assert_eq!(fs::read_to_string(&script).unwrap(), "katibReload(7);\n");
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
    fn only_plain_html_and_slides_without_filters_render_in_process() {
        let (_d, vault, index) = setup(
            "export-in-process-which",
            &[
                ("a.md", "# A\n"),
                ("f.md", "---\nformat:\n  html:\n    filters: [x.lua]\n---\n"),
            ],
        );
        let a = stage(&vault, &index, "a").unwrap();
        assert!(in_process(&a, Format::Html) && in_process(&a, Format::Revealjs));
        assert!(!in_process(&a, Format::Pdf) && !in_process(&a, Format::Docx));
        assert!(!in_process(
            &stage(&vault, &index, "f").unwrap(),
            Format::Html
        ));
        for defaults in ["filters: [x.lua]\n", "project:\n  type: website\n"] {
            fs::write(vault.root().join(".katib/quarto.yml"), defaults).unwrap();
            assert!(
                !in_process(&stage(&vault, &index, "a").unwrap(), Format::Html),
                "{defaults}"
            );
        }
    }

    #[test]
    fn q2_leaves_out_a_content_hidden_div() {
        let (_d, vault, index) = setup(
            "export-content-hidden",
            &[(
                "n.md",
                "# N\n\nBefore.\n\n::: {.content-hidden}\nSECRET instruction.\n:::\n\nAfter.\n",
            )],
        );
        let staged = stage(&vault, &index, "n").unwrap();
        let out = render_in_process(&staged, Format::Html, &AtomicBool::new(false)).unwrap();
        let html = fs::read_to_string(&out).unwrap();
        assert!(
            html.contains("Before.") && html.contains("After."),
            "{html}"
        );
        assert!(!html.contains("SECRET"), "{html}");
    }

    #[test]
    fn q2_renders_a_note_in_process_with_its_files_and_the_vault_defaults() {
        let (_d, vault, index) = setup(
            "export-in-process",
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
        let out = render_in_process(&staged, Format::Html, &no).unwrap();
        let dir = vault.root().join(".katib/out/n/note_html");
        assert!(
            out.canonicalize()
                .unwrap()
                .starts_with(dir.canonicalize().unwrap())
        );
        let html = fs::read_to_string(&out).unwrap();
        for part in ["Mine", "From the vault", "See other.", "print(6 * 7)"] {
            assert!(html.contains(part), "{part}: {html}");
        }
        assert!(!html.contains("Theirs") && !html.contains(">42<"), "{html}");
        assert!(dir.join("img/a.svg").is_file());

        // A second export replaces the first; slides go to their own folder.
        fs::write(dir.join("stale.txt"), "").unwrap();
        render_in_process(&staged, Format::Html, &no).unwrap();
        assert!(!dir.join("stale.txt").exists());
        let deck = render_in_process(&staged, Format::Revealjs, &no).unwrap();
        assert!(fs::read_to_string(&deck).unwrap().contains("reveal"));
        let slides = vault.root().join(".katib/out/n/note_revealjs");
        assert!(
            deck.canonicalize()
                .unwrap()
                .starts_with(slides.canonicalize().unwrap())
        );

        let yes = AtomicBool::new(true);
        assert!(matches!(
            render_in_process(&staged, Format::Html, &yes),
            Err(ExportError::Cancelled)
        ));
    }

    #[test]
    fn q2_writes_to_the_vault_when_the_vault_path_is_relative() {
        // Relative to the working folder and without `..`, as `katib demo` gives;
        // `target/` is ignored by git.
        let rel = PathBuf::from(format!("target/katib-test-relative-{}", std::process::id()));
        let dir = TempDir(rel.clone());
        dir.write("n.md", "# N\n");
        let vault = Vault::open(&rel).unwrap();
        let mut index = Index::open(&vault).unwrap();
        index.sync(&vault).unwrap();
        let staged = stage(&vault, &index, "n").unwrap();
        let out = render_in_process(&staged, Format::Html, &AtomicBool::new(false)).unwrap();
        drop(staged);
        assert!(out.is_file(), "{}", out.display());
        assert!(rel.join(".katib/out/n_html").is_dir());
    }

    #[test]
    fn q2_in_process_refuses_what_its_parser_rejects() {
        let (_d, vault, index) = setup("export-in-process-error", &[("n.md", "A **bold\n")]);
        let staged = stage(&vault, &index, "n").unwrap();
        let no = AtomicBool::new(false);
        assert!(matches!(
            render_in_process(&staged, Format::Html, &no),
            Err(ExportError::Q2(_))
        ));
    }

    #[test]
    fn q2_renders_inch_marks_that_its_parser_rejects() {
        let text = "A 5\" panel, \"quoted\".\n\n| Item | Cost |\n|---|---|\n| 7\" screen | 9 |\n";
        let fixed = q2_escape_quotes(text).unwrap();
        assert_eq!(
            fixed,
            "A 5\\\" panel, \"quoted\".\n\n| Item | Cost |\n|---|---|\n| 7\\\" screen | 9 |\n"
        );
        assert_eq!(q2_escape_quotes(&fixed), None);
        assert_eq!(q2_escape_quotes("A **bold\n"), None);

        let (_d, vault, index) = setup("export-in-process-inch", &[("n.md", text)]);
        let staged = stage(&vault, &index, "n").unwrap();
        let no = AtomicBool::new(false);
        let html =
            fs::read_to_string(render_in_process(&staged, Format::Html, &no).unwrap()).unwrap();
        for part in ["5&quot; panel", "\u{201c}quoted\u{201d}", "7&quot; screen"] {
            assert!(html.contains(part), "{part}: {html}");
        }
    }
}
