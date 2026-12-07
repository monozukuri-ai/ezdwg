// AC1009 (AutoCAD R11/R12) drawings: converted to AC1015 before they are read.

fn count_dict<'py>(
    py: Python<'py>,
    counts: &std::collections::BTreeMap<String, usize>,
) -> PyResult<Bound<'py, pyo3::types::PyDict>> {
    let dict = pyo3::types::PyDict::new_bound(py);
    for (key, value) in counts {
        dict.set_item(key, *value)?;
    }
    Ok(dict)
}

/// Rebuild the AC1009 drawing at `path` as an AC1015 drawing at `output_path`.
///
/// Returns what the conversion read, wrote, changed and left out:
/// `source_version`, `target_version`, `source_codepage`, `codepage` and the
/// count dictionaries `records`, `written`, `changes`, `skipped` and `partial`.
#[pyfunction]
pub fn convert_pre_r13_dwg(py: Python<'_>, path: &str, output_path: &str) -> PyResult<PyObject> {
    let bytes = file_open::read_file(path).map_err(to_py_err)?;
    let (converted, report) = py
        .allow_threads(|| crate::pre_r13::convert_to_r2000(&bytes))
        .map_err(to_py_err)?;
    drop(bytes);
    crate::atomic_write::atomic_write(Path::new(output_path), &converted)
        .map_err(|err| PyIOError::new_err(err.to_string()))?;
    let out = pyo3::types::PyDict::new_bound(py);
    out.set_item("source_version", &report.source_version)?;
    out.set_item("target_version", "AC1015")?;
    out.set_item("source_codepage", report.source_codepage)?;
    out.set_item("codepage", report.codepage)?;
    out.set_item("records", count_dict(py, &report.records)?)?;
    out.set_item("written", count_dict(py, &report.written)?)?;
    out.set_item("changes", count_dict(py, &report.changes)?)?;
    out.set_item("skipped", count_dict(py, &report.skipped)?)?;
    out.set_item("partial", count_dict(py, &report.partial)?)?;
    Ok(out.into())
}
