//! The `edikt` CLI.
//!
//! Execution model is sed-shaped: read stdin (or files), apply an expression,
//! write stdout. Dispatches query, mutation, and conversion modes across all
//! formats (JSONC/JSON5, INI, `.env`/`.properties`, TOML, YAML, KDL, Markdown
//! frontmatter) over the format-agnostic `Document` seam.
//!
//! Exit codes are sed-shaped: 0 = success, including a query that matched
//! nothing (a silent no-op, like sed with no matching address); 2 = parse /
//! evaluation / I/O error. `--exit-status` opts into jq's 1-on-no-results for
//! presence tests.

use anyhow::{Context, Result, bail};
use clap::Parser;
use edikt_core::{Commented, Document, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod cli;
mod color;
mod diff;
mod format;
mod io;
mod render;
mod vivify;

use cli::{Args, ColorWhen, Directives, join_pipe, munge_args, parse_script};
use format::{Format, detect_format, format_from_name, parse_document};
use io::{display_path, read_inputs, write_in_place};
use render::{render_value, terminated, unknown_function_name, warn};
use vivify::{create_note, scoped_edit, unmatched_targets, would_create};

fn main() -> ExitCode {
    let args = Args::parse_from(munge_args());
    #[cfg(feature = "watch")]
    if args.watch {
        return match watch_loop(args) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("edikt: {e:#}");
                ExitCode::from(2)
            }
        };
    }
    // Packager outputs (hidden flags): the binary is its own doc generator,
    // so release archives and package builds need no extra tooling.
    if let Some(shell) = args.completions {
        use clap::CommandFactory;
        clap_complete::generate(shell, &mut Args::command(), "edikt", &mut std::io::stdout());
        return ExitCode::SUCCESS;
    }
    if args.manpage {
        use clap::CommandFactory;
        let man = clap_mangen::Man::new(Args::command());
        if let Err(e) = man.render(&mut std::io::stdout()) {
            eprintln!("edikt: rendering man page: {e}");
            return ExitCode::from(2);
        }
        return ExitCode::SUCCESS;
    }
    match run(args) {
        Ok(code) => code,
        Err(e) => {
            // `{:#}` prints the full context chain (e.g. "<stdin>: path not
            // found: .a.b"), so the location and the cause both surface.
            eprintln!("edikt: {e:#}");
            ExitCode::from(2)
        }
    }
}

/// Resolve a leading `^dN` document selector for a mutation. Errors if the
/// index is out of range; on a single-document input returns the unwrapped body
/// (so `^d0` works on any format, not just multi-document YAML); on a genuine
/// multi-document input returns `None`, keeping the selector for the edit path
/// to scope to that document.
fn resolve_doc_select(
    expr: &edikt_core::Expr,
    doc: &dyn Document,
) -> Result<Option<edikt_core::Expr>> {
    let edikt_core::Expr::DocSelect(idx, body) = expr else {
        return Ok(None);
    };
    let count = doc.to_values().len();
    edikt_core::check_doc_index(*idx, count)?;
    if count == 1 {
        Ok(Some((**body).clone()))
    } else {
        Ok(None)
    }
}

fn escape_ascii(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            result.push(c);
        } else {
            let code = c as u32;
            if code <= 0xFFFF {
                result.push_str(&format!("\\u{:04x}", code));
            } else {
                let c = code - 0x10000;
                let high = 0xD800 + (c >> 10);
                let low = 0xDC00 + (c & 0x3FF);
                result.push_str(&format!("\\u{:04x}\\u{:04x}", high, low));
            }
        }
    }
    result
}

/// Resolved CLI program, files, and effective input/output formats.
struct Invocation {
    program: String,
    files: Vec<String>,
    hard_out: Option<Format>,
    explicit_out: Option<Format>,
    forced_type: Option<String>,
}

/// Gather `-f` scripts and `-e` expressions, resolve format precedence, and
/// split operands into `(program, files)`.
fn resolve_invocation(args: &Args) -> Result<Invocation> {
    let mut directives = Directives::default();
    let mut sources: Vec<String> = Vec::new();
    for path in &args.script_files {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("reading script {}", path.display()))?;
        let (d, body) = parse_script(&raw);
        if d.to.is_some() {
            directives.to = d.to;
        }
        if d.ty.is_some() {
            directives.ty = d.ty;
        }
        if !body.trim().is_empty() {
            sources.push(body);
        }
    }
    sources.extend(args.exprs.iter().cloned());

    let out_from_directive = directives.to.as_deref().map(format_from_name).transpose()?;
    let hard_out = args.output_format()?.or(out_from_directive);
    let explicit_out = args
        .output_format()?
        .or_else(|| {
            args.output
                .as_deref()
                .and_then(|p| detect_format(Some(p), None).ok())
        })
        .or(out_from_directive);
    let forced_type: Option<String> = args.format.clone().or(directives.ty);

    let (program, files): (String, Vec<String>) = if !sources.is_empty() {
        (join_pipe(&sources), args.operands.clone())
    } else if let Some(first) = args.operands.first() {
        let p = Path::new(first);
        if explicit_out.is_some() && (first == "-" || (p.exists() && !p.is_dir())) {
            (".".to_string(), args.operands.clone())
        } else {
            (first.clone(), args.operands[1..].to_vec())
        }
    } else if explicit_out.is_some() {
        (".".to_string(), Vec::new())
    } else {
        bail!("no expression given (pass an expression, or -e/-f)");
    };

    Ok(Invocation {
        program,
        files,
        hard_out,
        explicit_out,
        forced_type,
    })
}

fn should_colorize(when: ColorWhen) -> bool {
    match when {
        ColorWhen::Always => true,
        ColorWhen::Never => false,
        ColorWhen::Auto => {
            std::env::var_os("NO_COLOR").is_none()
                && std::io::IsTerminal::is_terminal(&std::io::stdout())
        }
    }
}

fn is_json_family(fmt: Format) -> bool {
    matches!(fmt, Format::Json | Format::Jsonc)
}

#[cfg(feature = "watch")]
fn watch_loop(args: Args) -> Result<ExitCode> {
    use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
    use std::collections::HashSet;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let inv = resolve_invocation(&args)?;
    if inv.files.is_empty() || inv.files.iter().any(|f| f == "-") {
        bail!("--watch requires at least one file operand (cannot watch stdin)");
    }

    let mut watched_files: HashSet<PathBuf> = HashSet::new();
    let mut watched_dirs: HashSet<PathBuf> = HashSet::new();
    for f in &inv.files {
        let p = Path::new(f);
        let canon = fs::canonicalize(p).with_context(|| format!("failed to locate {f}"))?;
        let dir = canon
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        watched_files.insert(canon);
        watched_dirs.insert(dir);
    }

    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let mut watcher =
        RecommendedWatcher::new(tx, Config::default()).context("failed to create file watcher")?;

    for dir in &watched_dirs {
        watcher
            .watch(dir, RecursiveMode::NonRecursive)
            .with_context(|| format!("failed to watch {}", dir.display()))?;
    }

    // Initial run.
    if let Err(e) = run(args.clone()) {
        eprintln!("edikt: {e:#}");
    }

    // Debounced watch loop: watching parent dirs catches atomic-save editors.
    let debounce = Duration::from_millis(50);
    loop {
        match rx.recv() {
            Ok(Ok(event)) => {
                let hits_target = event.paths.iter().any(|ep| {
                    fs::canonicalize(ep)
                        .map(|c| watched_files.contains(&c))
                        .unwrap_or_else(|_| {
                            // Atomic rename can momentarily remove the path; match file name in parent.
                            watched_files.iter().any(|wf| {
                                wf.file_name() == ep.file_name() && wf.parent() == ep.parent()
                            })
                        })
                });
                if !hits_target {
                    continue;
                }
                // Drain events inside the debounce window.
                let deadline = Instant::now() + debounce;
                while let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                    if rx.recv_timeout(rem).is_err() {
                        break;
                    }
                }
                if let Err(e) = run(args.clone()) {
                    eprintln!("edikt: {e:#}");
                }
            }
            Ok(Err(e)) => {
                eprintln!("edikt: watch error: {e}");
            }
            Err(_) => break,
        }
    }

    Ok(ExitCode::SUCCESS)
}

struct InputOutcome {
    emitted: bool,
    changed: bool,
    unmatched_edit: bool,
}

fn emit_output(
    out: &str,
    use_color: bool,
    color_as_json: bool,
    ascii_output: bool,
    join_output: bool,
    raw_output0: bool,
) {
    let rendered = if ascii_output {
        escape_ascii(out)
    } else {
        out.to_string()
    };
    let rendered = if use_color && color_as_json {
        color::colorize_json(&rendered)
    } else {
        rendered
    };
    if join_output {
        print!("{}", rendered.trim_end_matches(['\r', '\n']));
    } else if raw_output0 {
        print!("{}\0", rendered.trim_end_matches(['\r', '\n']));
    } else if out.ends_with('\n') {
        print!("{rendered}");
    } else {
        println!("{rendered}");
    }
}

fn validate_var_name(name: &str) -> Result<String> {
    if let Some(stripped) = name.strip_prefix('$') {
        bail!("variable name `{name}` must not include leading `$`; pass `{stripped}` instead");
    }
    let mut chars = name.chars();
    let ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !ok {
        bail!("invalid variable name `{name}` (expected [A-Za-z_][A-Za-z0-9_]*)");
    }
    Ok(name.to_string())
}

fn collect_vars(args: &Args) -> Result<Vec<(String, Value)>> {
    let mut vars = Vec::new();
    for [k, v] in args.args.as_chunks::<2>().0 {
        let name = validate_var_name(k)?;
        vars.push((name, Value::Str(v.clone())));
    }
    for [k, v] in args.argjsons.as_chunks::<2>().0 {
        let name = validate_var_name(k)?;
        let doc = edikt_jsonc::parse(v)
            .with_context(|| format!("parsing --argjson value for `{name}`"))?;
        vars.push((name, doc.to_value()));
    }
    Ok(vars)
}

fn run(args: Args) -> Result<ExitCode> {
    let inv = resolve_invocation(&args)?;
    let vars = collect_vars(&args)?;
    let expr = edikt_core::parse(&inv.program)
        .with_context(|| format!("bad expression `{}`", inv.program))?
        .bind_vars(&vars)
        .with_context(|| format!("in expression `{}`", inv.program))?;
    let is_mutation = expr.is_mutation();

    if is_mutation && let Some(out) = inv.hard_out {
        bail!(
            "cannot combine a mutation with an output format (--{}); edit first, then convert",
            out.name()
        );
    }
    if (args.check || args.diff) && !is_mutation {
        bail!("--check and --diff require a mutating expression");
    }
    if args.in_place.is_some() && !is_mutation && inv.explicit_out.is_none() {
        bail!("in-place (-i) needs a mutating expression or an output format (-T)");
    }
    if args.slurp && is_mutation {
        bail!("--slurp (-s) is for queries and conversions, not mutations");
    }

    let use_color = should_colorize(args.color);

    // `--slurp` combines all input documents' values into a single in-memory
    // array, avoiding a lossy JSON round-trip (non-finite numbers survive for
    // JSONC/YAML/TOML targets, and no synthetic `slurp.json` filename exists).
    if args.slurp {
        return run_slurp(&args, &inv, &expr, use_color);
    }

    let mut file_out: Vec<String> = Vec::new();
    let mut emitted = false;
    let mut changed = false;
    let mut unmatched_edit = false;

    if args.batch && !inv.files.is_empty() && !args.null_input {
        let mut ok_count = 0usize;
        let mut err_count = 0usize;
        for f in &inv.files {
            let res = (|| -> Result<InputOutcome> {
                let (path, src) = if f == "-" {
                    (None, io::read_stdin()?)
                } else {
                    let p = PathBuf::from(f);
                    let s = fs::read_to_string(&p)
                        .with_context(|| format!("reading {}", p.display()))?;
                    (Some(p), s)
                };
                process_input(
                    &args,
                    &inv,
                    &expr,
                    is_mutation,
                    use_color,
                    path.as_deref(),
                    &src,
                    &mut file_out,
                )
            })();
            match res {
                Ok(outcome) => {
                    ok_count += 1;
                    emitted |= outcome.emitted;
                    changed |= outcome.changed;
                    unmatched_edit |= outcome.unmatched_edit;
                }
                Err(e) => {
                    err_count += 1;
                    eprintln!("edikt: error: {f}: {e:#}");
                }
            }
        }
        eprintln!("edikt: batch: {ok_count} succeeded, {err_count} failed");
        if let Some(p) = &args.output
            && emitted
        {
            fs::write(p, terminated(&file_out))
                .with_context(|| format!("writing {}", p.display()))?;
        }
        if err_count > 0 {
            return Ok(ExitCode::from(2));
        }
        if args.exit_status && unmatched_edit {
            return Ok(ExitCode::from(1));
        }
        if args.check {
            return Ok(if changed {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            });
        }
        return Ok(if emitted || !args.exit_status {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        });
    }

    let inputs = if args.null_input {
        vec![(None, "null".to_string())]
    } else {
        read_inputs(&inv.files)?
    };

    for (path, src) in &inputs {
        let outcome = process_input(
            &args,
            &inv,
            &expr,
            is_mutation,
            use_color,
            path.as_deref(),
            src,
            &mut file_out,
        )?;
        emitted |= outcome.emitted;
        changed |= outcome.changed;
        unmatched_edit |= outcome.unmatched_edit;
    }

    // Write the -o sink once, after all inputs, and only if something matched.
    if let Some(p) = &args.output
        && emitted
    {
        fs::write(p, terminated(&file_out)).with_context(|| format!("writing {}", p.display()))?;
    }

    if args.exit_status && unmatched_edit {
        return Ok(ExitCode::from(1));
    }
    if args.check {
        return Ok(if changed {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        });
    }
    Ok(if emitted || !args.exit_status {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn run_slurp(
    args: &Args,
    inv: &Invocation,
    expr: &edikt_core::Expr,
    use_color: bool,
) -> Result<ExitCode> {
    let inputs = read_inputs(&inv.files)?;
    let mut all_values: Vec<Value> = Vec::new();
    let mut any_comments = false;
    for (path, src) in &inputs {
        let loc = display_path(path.as_deref());
        let fmt = detect_format(path.as_deref(), inv.forced_type.as_deref())?;
        let doc = parse_document(fmt, src).with_context(|| loc.clone())?;
        any_comments |= doc.has_comments();
        all_values.extend(doc.to_values());
    }
    if expr.has_comment() {
        bail!("comment queries (`#` / `comments`) are not supported with --slurp");
    }
    let root = Value::Array(all_values);
    let target = inv.explicit_out.unwrap_or(Format::Json);
    let results = edikt_core::eval(expr, &root).map_err(|e| {
        match unknown_function_name(&e.to_string())
            .and_then(|name| edikt_core::hyphen_hint_for_unknown_function(&inv.program, name))
        {
            Some(hint) => anyhow::anyhow!("{e}; {hint}"),
            None => anyhow::Error::new(e),
        }
    })?;
    if any_comments
        && expr.projects_input()
        && results
            .iter()
            .any(|r| matches!(r, Value::Array(_) | Value::Object(_)))
    {
        warn(args.strict, "<slurp>", &["comments were dropped"])?;
    }
    let mut outputs = Vec::new();
    for r in &results {
        outputs.push(render_value(
            args,
            r,
            None,
            target,
            inv.explicit_out.is_some(),
            "<slurp>",
        )?);
    }
    let emitted = !outputs.is_empty();
    if let Some(p) = &args.output {
        if emitted {
            let rendered: Vec<String> = if args.ascii_output {
                outputs.iter().map(|s| escape_ascii(s)).collect()
            } else {
                outputs
            };
            fs::write(p, terminated(&rendered))
                .with_context(|| format!("writing {}", p.display()))?;
        }
    } else {
        for out in &outputs {
            let color_json = is_json_family(target)
                && (inv.explicit_out.is_some()
                    || out.starts_with(['{', '['])
                    || matches!(out.trim(), "true" | "false" | "null"));
            emit_output(
                out,
                use_color,
                color_json,
                args.ascii_output,
                args.join_output,
                args.raw_output0,
            );
        }
    }
    Ok(if emitted || !args.exit_status {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

#[allow(clippy::too_many_arguments)]
fn process_input(
    args: &Args,
    inv: &Invocation,
    expr: &edikt_core::Expr,
    is_mutation: bool,
    use_color: bool,
    path: Option<&Path>,
    src: &str,
    file_out: &mut Vec<String>,
) -> Result<InputOutcome> {
    let loc = display_path(path);
    let in_fmt = if args.null_input && inv.forced_type.is_none() {
        Format::Json
    } else {
        detect_format(path, inv.forced_type.as_deref())?
    };
    let mut doc = parse_document(in_fmt, src).with_context(|| loc.clone())?;

    if is_mutation {
        let unwrapped = resolve_doc_select(expr, doc.as_ref()).with_context(|| loc.clone())?;
        let mexpr: &edikt_core::Expr = unwrapped.as_ref().unwrap_or(expr);
        let mut unmatched_edit = false;
        if mexpr.has_comment() {
            let unmatched = unmatched_targets(mexpr, &doc.to_values());
            let warnings = edikt_core::apply_comment_mutation(doc.as_mut(), mexpr)
                .with_context(|| loc.clone())?;
            for lhs in &unmatched {
                eprintln!("edikt: note: {loc}: `{lhs}` matched nothing; no change");
            }
            unmatched_edit |= !unmatched.is_empty();
            warn(args.strict, &loc, &warnings)?;
        } else {
            let (creating, unmatched) = if scoped_edit(mexpr) {
                (Vec::<String>::new(), Vec::<String>::new())
            } else {
                let values = doc.to_values();
                let mut notes = Vec::new();
                for (di, p) in would_create(mexpr, &values) {
                    notes.push(create_note(di, values.len(), &p));
                }
                (notes, unmatched_targets(mexpr, &values))
            };
            if args.no_vivify
                && let Some(note) = creating.first()
            {
                bail!("{loc}: {note}; not auto-creating (--no-vivify)");
            }
            let warnings = doc.apply(mexpr).with_context(|| loc.clone())?;
            for note in &creating {
                eprintln!("edikt: note: {loc}: {note}");
            }
            for lhs in &unmatched {
                eprintln!("edikt: note: {loc}: `{lhs}` matched nothing; no change");
            }
            unmatched_edit |= !unmatched.is_empty();
            warn(args.strict, &loc, &warnings)?;
        }
        let out = doc.to_source();
        if args.check {
            return Ok(InputOutcome {
                emitted: true,
                changed: out != src,
                unmatched_edit,
            });
        }
        if args.diff {
            let label = path
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "<stdin>".to_string());
            let d = diff::unified_diff(src, &out, &label);
            if !d.is_empty() {
                if use_color {
                    print!("{}", color::colorize_diff(&d));
                } else {
                    print!("{d}");
                }
            }
            if args.in_place.is_some() {
                let p = path.context("cannot edit stdin in place; pass a file")?;
                write_in_place(p, &args.in_place, &out)?;
            } else if args.output.is_some() {
                file_out.push(out);
            }
            return Ok(InputOutcome {
                emitted: true,
                changed: !d.is_empty(),
                unmatched_edit,
            });
        }
        if args.in_place.is_some() {
            let p = path.context("cannot edit stdin in place; pass a file")?;
            write_in_place(p, &args.in_place, &out)?;
        } else if args.output.is_some() {
            file_out.push(if args.ascii_output {
                escape_ascii(&out)
            } else {
                out
            });
        } else {
            let out_s = if args.ascii_output {
                escape_ascii(&out)
            } else {
                out
            };
            if use_color && is_json_family(in_fmt) {
                print!("{}", color::colorize_json(&out_s));
            } else {
                print!("{out_s}");
            }
        }
        return Ok(InputOutcome {
            emitted: true,
            changed: false,
            unmatched_edit,
        });
    }

    // Query / conversion.
    let target = inv
        .explicit_out
        .or_else(|| doc.inner_format().and_then(|n| format_from_name(n).ok()))
        .unwrap_or(in_fmt);
    let results = if expr.has_comment() {
        let all = doc.to_commented_all();
        if all.is_empty() {
            bail!("{loc}: this format has no comments to query");
        }
        let (selected, body): (Vec<&edikt_core::Commented>, &edikt_core::Expr) = match expr {
            edikt_core::Expr::DocSelect(idx, body) => {
                edikt_core::check_doc_index(*idx, all.len()).with_context(|| loc.clone())?;
                (vec![&all[*idx]], body)
            }
            _ => (all.iter().collect(), expr),
        };
        let mut out = Vec::new();
        for c in selected {
            out.extend(edikt_core::eval_with_comments(body, c).with_context(|| loc.clone())?);
        }
        out
    } else {
        let values = doc.to_values();
        let (selected, body): (Vec<Value>, &edikt_core::Expr) = match expr {
            edikt_core::Expr::DocSelect(idx, body) => {
                edikt_core::check_doc_index(*idx, values.len()).with_context(|| loc.clone())?;
                (values.into_iter().nth(*idx).into_iter().collect(), body)
            }
            _ => (values, expr),
        };
        let mut out = Vec::new();
        for value in selected {
            let evaluated =
                edikt_core::eval(body, &value).map_err(|e| {
                    match unknown_function_name(&e.to_string()).and_then(|name| {
                        edikt_core::hyphen_hint_for_unknown_function(&inv.program, name)
                    }) {
                        Some(hint) => anyhow::anyhow!("{e}; {hint}"),
                        None => anyhow::Error::new(e),
                    }
                });
            out.extend(evaluated.with_context(|| loc.clone())?);
        }
        out
    };

    let slices: Option<Vec<String>> = if target == in_fmt {
        expr.as_path()
            .map(|p| doc.source_slice(p))
            .filter(|s| s.len() == results.len())
    } else {
        None
    };

    let annotated: Option<Vec<Commented>> = expr
        .as_path()
        .and_then(|p| {
            doc.to_commented()
                .map(|c| c.descend(p).into_iter().cloned().collect::<Vec<_>>())
        })
        .filter(|a| a.len() == results.len());

    if target != in_fmt
        && annotated.is_none()
        && !expr.has_comment()
        && expr.projects_input()
        && doc.has_comments()
        && results
            .iter()
            .any(|r| matches!(r, Value::Array(_) | Value::Object(_)))
    {
        warn(args.strict, &loc, &["comments were dropped"])?;
    }

    let mut outputs: Vec<(String, bool)> = Vec::new();
    for (i, r) in results.iter().enumerate() {
        let is_struct = matches!(r, Value::Array(_) | Value::Object(_));
        if is_struct && let Some(s) = slices.as_ref().map(|s| &s[i]) {
            outputs.push((s.clone(), is_json_family(target)));
            continue;
        }
        let rendered = render_value(
            args,
            r,
            annotated.as_ref().map(|a| &a[i]),
            target,
            inv.explicit_out.is_some(),
            &loc,
        )?;
        let color_json = is_json_family(target) && (is_struct || inv.explicit_out.is_some());
        outputs.push((rendered, color_json));
    }

    let emitted = !outputs.is_empty();
    if args.in_place.is_some() {
        let p = path.context("cannot convert stdin in place; pass a file")?;
        let texts: Vec<String> = outputs
            .into_iter()
            .map(|(s, _)| {
                if args.ascii_output {
                    escape_ascii(&s)
                } else {
                    s
                }
            })
            .collect();
        let joined = terminated(&texts);
        write_in_place(p, &args.in_place, &joined)?;
    } else if args.output.is_some() {
        for (s, _) in outputs {
            file_out.push(if args.ascii_output {
                escape_ascii(&s)
            } else {
                s
            });
        }
    } else {
        for (out, color_json) in &outputs {
            emit_output(
                out,
                use_color,
                *color_json,
                args.ascii_output,
                args.join_output,
                args.raw_output0,
            );
        }
    }

    Ok(InputOutcome {
        emitted,
        changed: false,
        unmatched_edit: false,
    })
}
