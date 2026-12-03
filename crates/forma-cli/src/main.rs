//! forma: Unix-composable headless 3D modeling CLI for AI agents.
//!
//! Usage:
//!   forma eval [--dialect pipe|compact] [--unit m|cm|mm|um|in|ft] [--strict|--no-strict] [--json] [--scene] [--model NAME [--iter LABEL] [--models-dir DIR] [--format EXT] [--no-render]] [--out FILE] [--render PNG] [--draw SVG] [file|-]
//!   forma render [--scene] [--size 512] [--view quad|front|back|right|left|top|iso] --out preview.png [file|-]
//!   forma draw [--scene] --out blueprint.svg [file|-]
//!   forma spec [--dialect pipe|compact] [--topic TOPIC] [--gbnf]
//!   forma version | --version | -V

use forma_core::{Scene, Unit};
use forma_lang::{eval_script, spec_topic, Dialect, SPEC_COMPACT, SPEC_PIPE, SPEC_PIPE_GBNF};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_MODELS_DIR_NAME: &str = "forma_Created_Models";

fn print_help() {
    println!(
        "forma {VERSION} — pure-Rust headless 3D polyhedral modeling engine for AI agents\n\
         \n\
         USAGE:\n\
           forma eval [--dialect pipe|compact] [--unit m|cm|mm|um|in|ft] [--strict|--no-strict] [--json] [--scene] [--model NAME [--iter LABEL] [--models-dir DIR] [--format glb|obj|stl|3mf|step|blend] [--no-render]] [--out path.(glb|obj|stl|3mf|step|blend)] [--render preview.png] [--size 512] [--view quad|front|back|right|left|top|iso] [--draw blueprint.svg] [file|-]\n\
           forma render [--scene] [--size 512] [--view quad|front|back|right|left|top|iso] --out preview.png [file|-]\n\
           forma draw [--scene] --out blueprint.svg [file|-]\n\
           forma spec [--dialect pipe|compact] [--topic TOPIC] [--gbnf]\n\
           forma version | --version | -V\n\
           forma --help\n\
         \n\
         MODEL ITERATION OUTPUT (--model NAME):\n\
           Automatically creates <models_dir>/<NAME>/v001/ (auto-incrementing v002, v003, ...)\n\
           and saves <NAME>.forma, <NAME>.<format> (default glb), and <NAME>_preview.png.\n\
           <models_dir> resolves from: --models-dir > FORMA_MODELS_DIR env > sibling '{DEFAULT_MODELS_DIR_NAME}' > ./{DEFAULT_MODELS_DIR_NAME}.\n\
         \n\
         EXIT CODES:\n\
           0  Success\n\
           1  Script, I/O, or export error\n\
           2  Invalid CLI usage or flag\n\
           3  Strict manifold/invariant check failed\n\
         \n\
         Reads modeling commands from file or stdin, runs automatic topological invariant checks,\n\
         emits compact spatial/topological diagnostics to stdout, and exports deterministically."
    );
}

fn sanitize_segment(raw: &str, kind: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{kind} cannot be empty"));
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return Err(format!("{kind} '{raw}' cannot contain path separators or '..'"));
    }
    let cleaned: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('_').to_string();
    if cleaned.is_empty() {
        return Err(format!("{kind} '{raw}' has no valid characters"));
    }
    Ok(cleaned)
}

fn resolve_models_root(explicit: Option<&Path>) -> PathBuf {
    if let Some(dir) = explicit {
        return dir.to_path_buf();
    }
    if let Ok(env_dir) = std::env::var("FORMA_MODELS_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        // Walk up from the executable to locate an existing sibling forma_Created_Models
        // or the Cargo workspace root (Cargo.toml) whose parent holds forma_Created_Models.
        let mut cur = exe.parent();
        for _ in 0..5 {
            let Some(dir) = cur else { break };
            let candidate = dir.join(DEFAULT_MODELS_DIR_NAME);
            if candidate.is_dir() {
                return candidate;
            }
            if dir.join("Cargo.toml").is_file() {
                if let Some(parent) = dir.parent() {
                    return parent.join(DEFAULT_MODELS_DIR_NAME);
                }
            }
            cur = dir.parent();
        }
    }
    PathBuf::from(DEFAULT_MODELS_DIR_NAME)
}

fn parse_iteration_number(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('v').or_else(|| name.strip_prefix('V'))?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let after = &rest[digits.len()..];
    if !after.is_empty() && !after.starts_with('_') && !after.starts_with('-') {
        return None;
    }
    digits.parse::<u32>().ok()
}

fn next_iteration_label(model_dir: &Path) -> String {
    let mut max_n: u32 = 0;
    if let Ok(entries) = std::fs::read_dir(model_dir) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                if let Some(name) = entry.file_name().to_str() {
                    if let Some(n) = parse_iteration_number(name) {
                        max_n = max_n.max(n);
                    }
                }
            }
        }
    }
    format!("v{:03}", max_n + 1)
}

fn is_bare_filename(path: &Path) -> bool {
    let mut comps = path.components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" || args[0] == "help" {
        print_help();
        return;
    }

    match args[0].as_str() {
        "version" | "--version" | "-V" => {
            println!("forma {VERSION}");
            return;
        }
        "spec" => {
            let mut dialect = Dialect::Pipe;
            let mut gbnf = false;
            let mut topic: Option<String> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--dialect" | "-d" => {
                        if i + 1 >= args.len() {
                            eprintln!("ERR: --dialect requires value (pipe|compact)");
                            process::exit(2);
                        }
                        dialect = Dialect::parse_name(&args[i + 1]).unwrap_or_else(|e| {
                            eprintln!("ERR: {e}");
                            process::exit(2);
                        });
                        i += 2;
                    }
                    "--topic" | "-t" => {
                        if i + 1 >= args.len() {
                            eprintln!("ERR: --topic requires value (deform|curves|uv|remesh|scene)");
                            process::exit(2);
                        }
                        topic = Some(args[i + 1].clone());
                        i += 2;
                    }
                    "--gbnf" => {
                        gbnf = true;
                        i += 1;
                    }
                    arg if arg.starts_with('-') => {
                        eprintln!("ERR: unknown flag '{arg}' for `forma spec`. Run `forma --help`.");
                        process::exit(2);
                    }
                    arg if topic.is_none() => {
                        topic = Some(arg.to_string());
                        i += 1;
                    }
                    arg => {
                        eprintln!("ERR: unexpected argument '{arg}' for `forma spec`. Run `forma --help`.");
                        process::exit(2);
                    }
                }
            }
            if let Some(t) = topic {
                match spec_topic(&t) {
                    Ok(s) => println!("{s}"),
                    Err(e) => {
                        eprintln!("ERR: {e}");
                        process::exit(2);
                    }
                }
            } else if gbnf {
                println!("{SPEC_PIPE_GBNF}");
            } else {
                println!(
                    "{}",
                    match dialect {
                        Dialect::Pipe => SPEC_PIPE,
                        Dialect::Compact => SPEC_COMPACT,
                    }
                );
            }
            return;
        }
        "eval" | "render" | "draw" => {}
        other => {
            eprintln!("ERR: unknown subcommand '{other}'. Run `forma --help`.");
            process::exit(2);
        }
    }

    let is_render_cmd = args[0] == "render";
    let is_draw_cmd = args[0] == "draw";
    let mut dialect = Dialect::Pipe;
    let mut unit: Option<Unit> = None;
    let mut strict = true;
    let mut game_mode = false;
    let mut max_tris: Option<usize> = None;
    let mut as_json = false;
    let mut export_scene = false;
    let mut out_path: Option<PathBuf> = None;
    let mut render_path: Option<PathBuf> = None;
    let mut draw_path: Option<PathBuf> = None;
    let mut render_size: usize = 512;
    let mut render_view: String = "quad".into();
    let mut in_file: Option<String> = None;
    let mut model_name: Option<String> = None;
    let mut iter_label: Option<String> = None;
    let mut models_dir: Option<PathBuf> = None;
    let mut model_format: String = "glb".into();
    let mut no_render = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--model" | "-m" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --model requires a model name");
                    process::exit(2);
                }
                model_name = Some(args[i + 1].clone());
                i += 2;
            }
            "--iter" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --iter requires an iteration label (e.g. v001 or v002_bevel)");
                    process::exit(2);
                }
                iter_label = Some(args[i + 1].clone());
                i += 2;
            }
            "--models-dir" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --models-dir requires a directory path");
                    process::exit(2);
                }
                models_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--format" | "-f" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --format requires an extension (glb|obj|stl|3mf|step|blend)");
                    process::exit(2);
                }
                model_format = args[i + 1].trim_start_matches('.').to_ascii_lowercase();
                i += 2;
            }
            "--no-render" => {
                no_render = true;
                i += 1;
            }
            "--dialect" | "-d" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --dialect requires value (pipe|compact)");
                    process::exit(2);
                }
                dialect = Dialect::parse_name(&args[i + 1]).unwrap_or_else(|e| {
                    eprintln!("ERR: {e}");
                    process::exit(2);
                });
                i += 2;
            }
            "--unit" | "-u" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --unit requires value (m|cm|mm|um|in|ft)");
                    process::exit(2);
                }
                unit = Some(Unit::parse(&args[i + 1]).unwrap_or_else(|e| {
                    eprintln!("ERR: {e}");
                    process::exit(2);
                }));
                i += 2;
            }
            "--out" | "-o" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --out requires path");
                    process::exit(2);
                }
                if is_render_cmd {
                    render_path = Some(PathBuf::from(&args[i + 1]));
                } else if is_draw_cmd {
                    draw_path = Some(PathBuf::from(&args[i + 1]));
                } else {
                    out_path = Some(PathBuf::from(&args[i + 1]));
                }
                i += 2;
            }
            "--render" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --render requires PNG path");
                    process::exit(2);
                }
                render_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--draw" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --draw requires SVG path");
                    process::exit(2);
                }
                draw_path = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--size" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --size requires pixel integer");
                    process::exit(2);
                }
                render_size = args[i + 1].parse().unwrap_or_else(|_| {
                    eprintln!("ERR: invalid --size '{}': expected positive integer", args[i + 1]);
                    process::exit(2);
                });
                i += 2;
            }
            "--view" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --view requires value (quad|front|back|right|left|top|iso)");
                    process::exit(2);
                }
                render_view = args[i + 1].clone();
                i += 2;
            }
            "--strict" => {
                strict = true;
                i += 1;
            }
            "--no-strict" => {
                strict = false;
                i += 1;
            }
            "--game" => {
                game_mode = true;
                i += 1;
            }
            "--max-tris" => {
                if i + 1 >= args.len() {
                    eprintln!("ERR: --max-tris requires a positive integer");
                    process::exit(2);
                }
                max_tris = Some(args[i + 1].parse().unwrap_or_else(|_| {
                    eprintln!("ERR: invalid --max-tris '{}': expected positive integer", args[i + 1]);
                    process::exit(2);
                }));
                i += 2;
            }
            "--json" => {
                as_json = true;
                i += 1;
            }
            "--scene" => {
                export_scene = true;
                i += 1;
            }
            arg if arg.starts_with('-') && arg != "-" => {
                eprintln!("ERR: unknown flag '{arg}'. Run `forma --help`.");
                process::exit(2);
            }
            arg => {
                if in_file.is_some() {
                    eprintln!("ERR: unexpected extra input file '{arg}' (only one script file is accepted)");
                    process::exit(2);
                }
                in_file = Some(arg.to_string());
                i += 1;
            }
        }
    }

    if is_render_cmd && render_path.is_none() && model_name.is_none() {
        eprintln!("ERR: `forma render` requires `--out preview.png` or `--model NAME`");
        process::exit(2);
    }
    if is_draw_cmd && draw_path.is_none() && model_name.is_none() {
        eprintln!("ERR: `forma draw` requires `--out blueprint.svg` or `--model NAME`");
        process::exit(2);
    }

    let resolved_model = match model_name.as_deref() {
        Some(raw) => {
            let safe_model = sanitize_segment(raw, "--model").unwrap_or_else(|e| {
                eprintln!("ERR: {e}");
                process::exit(2);
            });
            let safe_iter = match iter_label.as_deref() {
                Some(raw_iter) => Some(sanitize_segment(raw_iter, "--iter").unwrap_or_else(|e| {
                    eprintln!("ERR: {e}");
                    process::exit(2);
                })),
                None => None,
            };
            let root = resolve_models_root(models_dir.as_deref());
            let model_dir = root.join(&safe_model);
            let iter_name = safe_iter.unwrap_or_else(|| next_iteration_label(&model_dir));
            let iter_dir = model_dir.join(&iter_name);
            Some((safe_model, iter_dir))
        }
        None => None,
    };

    let src = match in_file.as_deref() {
        None | Some("-") => {
            let mut buf = String::new();
            if let Err(e) = io::stdin().read_to_string(&mut buf) {
                eprintln!("ERR: stdin read failed: {e}");
                process::exit(1);
            }
            buf
        }
        Some(path) => match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("ERR: cannot read '{path}': {e}");
                process::exit(1);
            }
        },
    };

    let mut scene = Scene::new();
    scene.strict_manifold = strict;
    scene.allow_open_surfaces = game_mode;
    if let Some(u) = unit {
        scene.unit = u;
    }

    match eval_script(&mut scene, dialect, &src) {
        Ok(obs) => {
            let total_tris: usize = obs.parts.values().map(|p| p.tris).sum();
            let over_tri_budget = max_tris.is_some_and(|limit| total_tris > limit);
            if (strict && !obs.ok) || over_tri_budget {
                if as_json {
                    println!("{}", serde_json::to_string(&obs).unwrap());
                } else {
                    println!("{}", obs.text);
                    if let Some(limit) = max_tris {
                        if total_tris > limit {
                            eprintln!("ERR: triangle budget exceeded (tris={total_tris} > --max-tris {limit})");
                        }
                    }
                }
                process::exit(3);
            }

            let mut saved_dir: Option<PathBuf> = None;
            if let Some((ref safe_model, ref iter_dir)) = resolved_model {
                if let Err(e) = std::fs::create_dir_all(iter_dir) {
                    eprintln!("ERR: cannot create output directory '{}': {e}", iter_dir.display());
                    process::exit(1);
                }
                let script_path = iter_dir.join(format!("{safe_model}.forma"));
                if let Err(e) = std::fs::write(&script_path, &src) {
                    eprintln!("ERR: cannot write script copy '{}': {e}", script_path.display());
                    process::exit(1);
                }
                if is_render_cmd {
                    render_path = Some(match render_path {
                        Some(p) if is_bare_filename(&p) => iter_dir.join(p),
                        Some(p) => p,
                        None => iter_dir.join(format!("{safe_model}_preview.png")),
                    });
                } else if is_draw_cmd {
                    draw_path = Some(match draw_path {
                        Some(p) if is_bare_filename(&p) => iter_dir.join(p),
                        Some(p) => p,
                        None => iter_dir.join(format!("{safe_model}_blueprint.svg")),
                    });
                } else {
                    out_path = Some(match out_path {
                        Some(p) if is_bare_filename(&p) => iter_dir.join(p),
                        Some(p) => p,
                        None => iter_dir.join(format!("{safe_model}.{model_format}")),
                    });
                    if !no_render {
                        render_path = Some(match render_path {
                            Some(p) if is_bare_filename(&p) => iter_dir.join(p),
                            Some(p) => p,
                            None => iter_dir.join(format!("{safe_model}_preview.png")),
                        });
                    }
                    if let Some(p) = draw_path.take() {
                        draw_path = Some(if is_bare_filename(&p) {
                            iter_dir.join(p)
                        } else {
                            p
                        });
                    }
                }
                saved_dir = Some(iter_dir.clone());
            }

            if let Some(ref out) = out_path {
                if export_scene {
                    if let Err(e) = scene.export_scene_path(out) {
                        eprintln!("ERR: scene export failed: {e}");
                        process::exit(1);
                    }
                } else if let Err(e) = scene.export(out, None) {
                    eprintln!("ERR: export failed: {e}");
                    process::exit(1);
                }
            }
            if let Some(ref png) = render_path {
                let res = if export_scene {
                    scene.render_preview_scene_view(png, render_size, &render_view)
                } else {
                    scene.render_preview_view(png, None, render_size, &render_view)
                };
                if let Err(e) = res {
                    eprintln!("ERR: render failed: {e}");
                    process::exit(1);
                }
            }
            if let Some(ref svg) = draw_path {
                let res = if export_scene {
                    scene.export_blueprint_svg_scene(svg)
                } else {
                    scene.export_blueprint_svg(svg, None)
                };
                if let Err(e) = res {
                    eprintln!("ERR: draw failed: {e}");
                    process::exit(1);
                }
            }
            if as_json {
                let mut val = serde_json::to_value(&obs).unwrap();
                if let (Some(obj), Some(dir)) = (val.as_object_mut(), saved_dir.as_ref()) {
                    obj.insert(
                        "saved_dir".to_string(),
                        serde_json::Value::String(dir.display().to_string()),
                    );
                }
                println!("{}", serde_json::to_string(&val).unwrap());
            } else {
                println!("{}", obs.text);
                if let Some(dir) = saved_dir {
                    println!("saved: {}", dir.display());
                }
            }
        }
        Err(e) => {
            if as_json {
                println!("{}", serde_json::json!({ "ok": false, "error": e }));
            } else {
                eprintln!("ERR: {e}");
            }
            process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_segment_accepts_safe_names_and_rejects_traversal() {
        assert_eq!(sanitize_segment("my_tank-turret", "--model").unwrap(), "my_tank-turret");
        assert_eq!(sanitize_segment("Sandbag Wall 01", "--model").unwrap(), "Sandbag_Wall_01");
        assert!(sanitize_segment("../evil", "--model").is_err());
        assert!(sanitize_segment("a/b", "--model").is_err());
        assert!(sanitize_segment("a\\b", "--model").is_err());
        assert!(sanitize_segment("   ", "--model").is_err());
    }

    #[test]
    fn parse_iteration_number_handles_standard_and_labeled_versions() {
        assert_eq!(parse_iteration_number("v001"), Some(1));
        assert_eq!(parse_iteration_number("v012_bevel"), Some(12));
        assert_eq!(parse_iteration_number("V3-test"), Some(3));
        assert_eq!(parse_iteration_number("notes"), None);
        assert_eq!(parse_iteration_number("v001extra"), None);
    }

    #[test]
    fn next_iteration_label_increments_from_existing_dirs() {
        let base = std::env::temp_dir().join(format!("forma_cli_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("v001")).unwrap();
        std::fs::create_dir_all(base.join("v002_refined")).unwrap();
        std::fs::create_dir_all(base.join("misc")).unwrap();
        assert_eq!(next_iteration_label(&base), "v003");
        let _ = std::fs::remove_dir_all(&base);
    }
}
