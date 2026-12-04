use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PluginFormat {
    Vst2,
    Vst3,
}

impl PluginFormat {
    pub fn display_label(&self) -> &'static str {
        match self {
            Self::Vst2 => "VST2 (.dll)",
            Self::Vst3 => "VST3 (.vst3)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannedPlugin {
    pub name: String,
    pub path: PathBuf,
    pub format: PluginFormat,
}

pub struct VstScanner;

impl VstScanner {
    /// Return standard default VST directories on 64-bit Windows
    pub fn default_system_paths() -> Vec<PathBuf> {
        let mut paths = Vec::new();

        if let Ok(common_files) = std::env::var("COMMONPROGRAMFILES") {
            paths.push(PathBuf::from(&common_files).join("VST3"));
            paths.push(PathBuf::from(&common_files).join("VST2"));
        } else {
            paths.push(PathBuf::from(r"C:\Program Files\Common Files\VST3"));
            paths.push(PathBuf::from(r"C:\Program Files\Common Files\VST2"));
        }

        if let Ok(prog_files) = std::env::var("ProgramFiles") {
            paths.push(PathBuf::from(&prog_files).join("VstPlugins"));
            paths.push(
                PathBuf::from(&prog_files)
                    .join("Steinberg")
                    .join("VstPlugins"),
            );
        } else {
            paths.push(PathBuf::from(r"C:\Program Files\VstPlugins"));
            paths.push(PathBuf::from(r"C:\Program Files\Steinberg\VstPlugins"));
        }

        // Also check Program Files (x86) Common Files
        if let Ok(prog_files_x86) = std::env::var("CommonProgramFiles(x86)") {
            paths.push(PathBuf::from(prog_files_x86).join("VST3"));
        }

        // Filter to existing directories
        paths.into_iter().filter(|p| p.is_dir()).collect()
    }

    /// Recursively scan directories for .vst3 and .dll plugins
    pub fn scan_paths(paths: &[PathBuf]) -> Vec<ScannedPlugin> {
        Self::scan_with_errors(paths).0
    }

    pub fn scan_with_errors(paths: &[PathBuf]) -> (Vec<ScannedPlugin>, Vec<String>) {
        let mut results = Vec::new();
        let mut errors = Vec::new();
        for dir in paths {
            Self::scan_dir_recursive(dir, &mut results, &mut errors, 0);
        }
        results.sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
        results.dedup_by(|a, b| a.path == b.path);
        (results, errors)
    }

    fn scan_dir_recursive(
        dir: &Path,
        results: &mut Vec<ScannedPlugin>,
        errors: &mut Vec<String>,
        depth: usize,
    ) {
        if depth > 4 {
            return;
        }

        match std::fs::read_dir(dir) {
            Err(error) => errors.push(format!("{} · {error}", dir.display())),
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");

                    // Skip common system / non-plugin files
                    if file_name.starts_with('.')
                        || file_name.to_lowercase().starts_with("uninstall")
                    {
                        continue;
                    }

                    if path.is_dir() {
                        // Check if directory is a .vst3 bundle
                        if file_name.to_lowercase().ends_with(".vst3") {
                            let name = file_name
                                .trim_end_matches(".vst3")
                                .trim_end_matches(".VST3")
                                .to_string();
                            results.push(ScannedPlugin {
                                name,
                                path: path.clone(),
                                format: PluginFormat::Vst3,
                            });
                        } else {
                            Self::scan_dir_recursive(&path, results, errors, depth + 1);
                        }
                    } else if path.is_file() {
                        let ext = path
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_lowercase();
                        if ext == "vst3" {
                            let name = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("VST3")
                                .to_string();
                            results.push(ScannedPlugin {
                                name,
                                path: path.clone(),
                                format: PluginFormat::Vst3,
                            });
                        } else if ext == "dll" {
                            let name = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("VST2")
                                .to_string();
                            results.push(ScannedPlugin {
                                name,
                                path: path.clone(),
                                format: PluginFormat::Vst2,
                            });
                        }
                    }
                }
            }
        }
    }
}
