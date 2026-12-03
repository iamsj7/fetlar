//! Several inputs (files or folders) converted in one process, a file per thread, each into its own output
//! file in one folder.
//!
//! Exit code: 0 when every file was converted, otherwise the code of the first input (in the order given)
//! that failed, with the same meaning as for one file. Every failure and warning is reported on stderr,
//! prefixed with the input's path.

use crate::{safe, Job, OUT_BUF, STACK_SIZE, THREADS_ENV};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Extensions read from a folder (any file named on the command line is tried, whatever its name).
const OFFICE: [&str; 16] = [
    "docx", "docm", "dotx", "dotm", "xlsx", "xlsm", "xltx", "xltm", "pptx", "pptm", "potx", "potm",
    "ppsx", "ppsm", "xls", "xlt",
];

/// Convert every input into the folder `out`.
pub fn run(inputs: &[String], out: Option<&str>, job: &Job) -> ExitCode {
    let Some(out) = out else {
        return usage("several inputs or a folder need -o <folder> to write the outputs into");
    };
    if inputs.iter().any(|i| i == "-") {
        return usage("`-` (stdin) can only be the one input");
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for input in inputs {
        let path = PathBuf::from(input);
        if !path.is_dir() {
            files.push(path);
            continue;
        }
        match office_files(&path) {
            Ok(found) => files.extend(found),
            Err(e) => {
                eprintln!("fetlar: {}: {}", safe(input), safe(&e.to_string()));
                return ExitCode::from(66);
            }
        }
    }
    if files.is_empty() {
        eprintln!("fetlar: no Office files to convert");
        return ExitCode::from(66);
    }
    let names = match output_names(&files, job.extension()) {
        Ok(names) => names,
        Err(msg) => return usage(&msg),
    };
    let out = Path::new(out);
    if let Err(e) = std::fs::create_dir_all(out) {
        eprintln!("fetlar: {}: {}", shown(out), safe(&e.to_string()));
        return ExitCode::from(74);
    }
    // Large files first, so that the last file to finish is a small one.
    let mut order: Vec<usize> = (0..files.len()).collect();
    let size = |i: &usize| {
        files
            .get(*i)
            .and_then(|f| std::fs::metadata(f).ok())
            .map_or(0, |m| m.len())
    };
    order.sort_by_cached_key(|i| std::cmp::Reverse(size(i)));
    let convert_all = || -> Vec<(usize, u8)> {
        order
            .par_iter()
            .with_max_len(1)
            .map(|&i| {
                let (Some(file), Some(name)) = (files.get(i), names.get(i)) else {
                    return (i, 70);
                };
                (i, one(file, &out.join(name), job))
            })
            .collect()
    };
    // Each file is read on a thread with a large stack, like a single file (deeply nested documents recurse).
    let codes = match rayon::ThreadPoolBuilder::new()
        .num_threads(threads())
        .stack_size(STACK_SIZE)
        .build()
    {
        Ok(pool) => pool.install(convert_all),
        Err(e) => {
            eprintln!("fetlar: cannot start threads: {}", safe(&e.to_string()));
            return ExitCode::from(70);
        }
    };
    let mut codes: Vec<(usize, u8)> = codes.into_iter().filter(|(_, c)| *c != 0).collect();
    codes.sort_unstable();
    match codes.first() {
        None => ExitCode::SUCCESS,
        Some(&(_, code)) => {
            eprintln!(
                "fetlar: {} of {} files could not be converted",
                codes.len(),
                files.len()
            );
            ExitCode::from(code)
        }
    }
}

/// Convert one file into `dest`: 0, or the exit code of its failure. Messages go to stderr in one write,
/// so that those of files converted at the same time do not interleave.
fn one(file: &Path, dest: &Path, job: &Job) -> u8 {
    let input = file.display().to_string();
    let (code, msg) = match std::fs::read(file) {
        Err(e) => (
            66,
            format!("fetlar: {}: {}\n", safe(&input), safe(&e.to_string())),
        ),
        Ok(data) => match job.convert(
            data,
            fetlar::InputFormat::from_path(file),
            &crate::title_of(&input),
        ) {
            Err((code, msg)) => (code, format!("fetlar: {}: {msg}\n", safe(&input))),
            Ok((text, warnings)) => {
                let mut msg: String = warnings
                    .iter()
                    .map(|w| format!("fetlar: {}: warning: {}\n", safe(&input), safe(w)))
                    .collect();
                if job.binary() && crate::same_file(file, dest) {
                    eprintln!(
                        "fetlar: {}: this would overwrite the input; write to another folder",
                        shown(dest)
                    );
                    return 74;
                }
                let written = std::fs::File::create(dest).and_then(|f| {
                    job.write_output(&mut std::io::BufWriter::with_capacity(OUT_BUF, f), &text)
                });
                match written {
                    Ok(()) => (0, msg),
                    Err(e) => {
                        msg.push_str(&format!(
                            "fetlar: {}: {}\n",
                            shown(dest),
                            safe(&e.to_string())
                        ));
                        (74, msg)
                    }
                }
            }
        },
    };
    if !msg.is_empty() {
        eprint!("{msg}");
    }
    code
}

/// The Office files directly in a folder (not in its subfolders), by name; hidden files and Office lock
/// files (`~$report.docx`) are left out.
fn office_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.starts_with('.') || name.starts_with("~$") || !OFFICE.contains(&ext.as_str()) {
            continue;
        }
        if path.is_file() {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

/// Output file names: the input's name with the format's extension (`report.docx` -> `report.md`). Inputs
/// that would share one (`report.docx` and `report.xlsx`) keep their own extension too
/// (`report.docx.md`, `report.xlsx.md`). Names are compared ignoring case, as macOS and Windows do.
fn output_names(files: &[PathBuf], ext: &str) -> Result<Vec<String>, String> {
    let stem = |f: &PathBuf| {
        f.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let full = |f: &PathBuf| {
        f.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let mut count: HashMap<String, usize> = HashMap::new();
    for f in files {
        *count.entry(stem(f).to_lowercase()).or_default() += 1;
    }
    let names: Vec<String> = files
        .iter()
        .map(|f| match count.get(&stem(f).to_lowercase()) {
            Some(1) => format!("{}.{ext}", stem(f)),
            _ => format!("{}.{ext}", full(f)),
        })
        .collect();
    let mut seen: HashMap<String, &PathBuf> = HashMap::new();
    for (name, f) in names.iter().zip(files) {
        if let Some(first) = seen.insert(name.to_lowercase(), f) {
            return Err(format!(
                "{} and {} would both be written to {}; convert them separately",
                shown(first),
                shown(f),
                safe(name)
            ));
        }
    }
    Ok(names)
}

/// Threads for converting files: `FETLAR_THREADS`, or all cores (0 lets rayon decide).
fn threads() -> usize {
    std::env::var(THREADS_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
        .unwrap_or(0)
}

/// A path as printed on stderr: control characters escaped (file names can hold terminal escapes).
fn shown(p: &Path) -> String {
    safe(&p.display().to_string())
}

/// A command-line mistake: the message and usage hint on stderr, exit code 2 (like other usage errors).
fn usage(msg: &str) -> ExitCode {
    eprintln!("fetlar: {msg}\nUsage: fetlar [OPTIONS] <INPUT>... -o <FOLDER>\nFor more information, try '--help'.");
    ExitCode::from(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn output_names_drop_the_extension_unless_two_inputs_share_a_name() {
        let names = output_names(&paths(&["a/report.docx", "b.xlsx", "c/Report.pptx"]), "md");
        assert_eq!(names.unwrap(), ["report.docx.md", "b.md", "Report.pptx.md"]);
    }

    #[test]
    fn the_same_file_name_twice_is_refused() {
        let err = output_names(&paths(&["a/x.docx", "b/x.docx"]), "txt").unwrap_err();
        assert!(err.contains("x.docx.txt"), "{err}");
    }
}
