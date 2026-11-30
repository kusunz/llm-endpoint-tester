use crate::port;
use pyo3::prelude::*;

pyo3::create_exception!(_native, ResponseFormatError, pyo3::exceptions::PyValueError);

fn error(message: String) -> PyErr {
    use pyo3::exceptions as e;
    let (kind, text) = message.split_once(": ").unwrap_or(("", message.as_str()));
    let text = text.to_string();
    match kind {
        "TypeError" => e::PyTypeError::new_err(text),
        "KeyError" => e::PyKeyError::new_err(text),
        "IndexError" => e::PyIndexError::new_err(text),
        "OverflowError" => e::PyOverflowError::new_err(text),
        "ZeroDivisionError" => e::PyZeroDivisionError::new_err(text),
        "AttributeError" => e::PyAttributeError::new_err(text),
        "RuntimeError" => e::PyRuntimeError::new_err(text),
        "NotImplementedError" => e::PyNotImplementedError::new_err(text),
        "LookupError" => e::PyLookupError::new_err(text),
        "ArithmeticError" => e::PyArithmeticError::new_err(text),
        "UnicodeError" => e::PyUnicodeError::new_err(text),
        "ValueError" => e::PyValueError::new_err(text),
        "ResponseFormatError" => ResponseFormatError::new_err(text),
        _ => e::PyValueError::new_err(message),
    }
}

fn from_python(value: &Bound<'_, PyAny>) -> PyResult<serde_json::Value> {
    crate::pyconv::FromPy::from_py(value).map_err(error)
}

fn to_python(py: Python<'_>, result: Result<serde_json::Value, String>) -> PyResult<Py<PyAny>> {
    crate::pyconv::ToPy::to_py(&result.map_err(error)?, py)
}

fn validate_endpoint_url_inner(
    url: Bound<'_, PyAny>,
    allowed_origins: String,
    resolve: bool,
    resolved_addresses: Option<Bound<'_, PyAny>>,
) -> Result<serde_json::Value, String> {
    let url: serde_json::Value = crate::pyconv::FromPy::from_py(&url)?;
    let resolved_addresses: Option<serde_json::Value> = match &resolved_addresses {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    let out = port::validate_endpoint_url(url, allowed_origins, resolve, resolved_addresses)?;
    Ok(out)
}

/// `validate_endpoint_url`.
#[pyfunction]
#[pyo3(name = "validate_endpoint_url", signature = (url, allowed_origins=String::from(""), *, resolve=false, resolved_addresses=None))]
fn validate_endpoint_url(
    py: Python<'_>,
    url: Bound<'_, PyAny>,
    allowed_origins: String,
    resolve: bool,
    resolved_addresses: Option<Bound<'_, PyAny>>,
) -> PyResult<Py<PyAny>> {
    validate_endpoint_url_inner(url, allowed_origins, resolve, resolved_addresses)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

#[pyfunction]
#[pyo3(name = "create_http_client", signature = ())]
fn create_http_client(py: Python<'_>) -> PyResult<Py<PyAny>> {
    Ok(py
        .import("endpoint_client")?
        .getattr("create_http_client")?
        .call0()?
        .unbind())
}

/// `media_format`.
#[pyfunction]
#[pyo3(name = "media_format", signature = (data))]
fn media_format(py: Python<'_>, data: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    to_python(py, port::media_format(from_python(&data)?))
}

/// `validate_upload`.
#[pyfunction]
#[pyo3(name = "validate_upload", signature = (upload, limit))]
fn validate_upload(py: Python<'_>, upload: Bound<'_, PyAny>, limit: f64) -> PyResult<Py<PyAny>> {
    to_python(py, port::validate_upload(from_python(&upload)?, limit))
}

fn read_limited_inner(
    chunks: Bound<'_, PyAny>,
    limit: Option<Bound<'_, PyAny>>,
    allow_empty: bool,
) -> Result<serde_json::Value, String> {
    let chunks: serde_json::Value = crate::pyconv::FromPy::from_py(&chunks)?;
    let limit: Option<serde_json::Value> = match &limit {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    let out = port::read_limited(chunks, limit, allow_empty)?;
    Ok(out)
}

/// `read_limited`.
#[pyfunction]
#[pyo3(name = "read_limited", signature = (chunks, limit=None, *, allow_empty=false))]
fn read_limited(
    py: Python<'_>,
    chunks: Bound<'_, PyAny>,
    limit: Option<Bound<'_, PyAny>>,
    allow_empty: bool,
) -> PyResult<Py<PyAny>> {
    read_limited_inner(chunks, limit, allow_empty)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

/// `decode_image`.
#[pyfunction]
#[pyo3(name = "decode_image", signature = (encoded))]
fn decode_image(py: Python<'_>, encoded: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    to_python(py, port::decode_image(from_python(&encoded)?))
}

/// `image_bytes`.
#[pyfunction]
#[pyo3(name = "image_bytes", signature = (data))]
fn image_bytes(py: Python<'_>, data: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    to_python(py, port::image_bytes(from_python(&data)?))
}

/// `format_stream_error`.
#[pyfunction]
#[pyo3(name = "format_stream_error", signature = (response, redact))]
fn format_stream_error(
    py: Python<'_>,
    response: Bound<'_, PyAny>,
    redact: Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    to_python(
        py,
        port::format_stream_error(from_python(&response)?, from_python(&redact)?),
    )
}

/// `chat_methods`.
#[pyfunction]
#[pyo3(name = "chat_methods", signature = (provider))]
fn chat_methods(py: Python<'_>, provider: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    to_python(py, port::chat_methods(from_python(&provider)?))
}

/// `available_operations`.
#[pyfunction]
#[pyo3(name = "available_operations", signature = (provider))]
fn available_operations(py: Python<'_>, provider: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    pyo3::types::PyDict::new(py).call_method1("get", (&provider,))?;
    to_python(py, port::available_operations(from_python(&provider)?))
}

/// `cloudflare_account_base`.
#[pyfunction]
#[pyo3(name = "cloudflare_account_base", signature = (base_url))]
fn cloudflare_account_base(py: Python<'_>, base_url: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    if !base_url.is_instance_of::<pyo3::types::PyString>() {
        py.import("urllib.parse")?
            .getattr("urlsplit")?
            .call1((&base_url,))?;
    }
    to_python(py, port::cloudflare_account_base(from_python(&base_url)?))
}

/// `gemini_usage`.
#[pyfunction]
#[pyo3(name = "gemini_usage", signature = (metadata))]
fn gemini_usage(py: Python<'_>, metadata: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    to_python(py, port::gemini_usage(from_python(&metadata)?))
}

#[pyfunction]
#[pyo3(name = "gemini_client", signature = (api_key, headers, *, api_version=String::from("v1beta")))]
fn gemini_client(
    py: Python<'_>,
    api_key: Bound<'_, PyAny>,
    headers: Bound<'_, PyAny>,
    api_version: String,
) -> PyResult<Py<PyAny>> {
    let options = pyo3::types::PyDict::new(py);
    options.set_item("api_version", api_version)?;
    Ok(py
        .import("endpoint_client")?
        .getattr("gemini_client")?
        .call((api_key, headers), Some(&options))?
        .unbind())
}

/// `list_gemini_models`.
#[pyfunction]
#[pyo3(name = "list_gemini_models", signature = (api_key, headers, method))]
fn list_gemini_models(
    py: Python<'_>,
    api_key: Bound<'_, PyAny>,
    headers: Bound<'_, PyAny>,
    method: Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    if !api_key.is_instance_of::<pyo3::types::PyString>()
        || !headers.is_instance_of::<pyo3::types::PyDict>()
    {
        let version = if method.eq("Gemini Live")? {
            "v1alpha"
        } else {
            "v1beta"
        };
        let client = gemini_client(py, api_key.clone(), headers.clone(), version.into())?;
        client.bind(py).call_method0("close")?;
    }
    to_python(
        py,
        port::list_gemini_models(
            from_python(&api_key)?,
            from_python(&headers)?,
            from_python(&method)?,
        ),
    )
}

/// `pcm_wave`.
#[pyfunction]
#[pyo3(name = "pcm_wave", signature = (data, rate))]
fn pcm_wave(py: Python<'_>, data: Bound<'_, PyAny>, rate: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    to_python(py, port::pcm_wave(from_python(&data)?, from_python(&rate)?))
}

/// `validate_request_header`.
#[pyfunction]
#[pyo3(name = "validate_request_header", signature = (name, value))]
fn validate_request_header(
    py: Python<'_>,
    name: Bound<'_, PyAny>,
    value: Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    to_python(
        py,
        port::validate_request_header(from_python(&name)?, from_python(&value)?),
    )
}

/// `read_media_url`.
#[pyfunction]
#[pyo3(name = "read_media_url", signature = (value))]
fn read_media_url(py: Python<'_>, value: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    to_python(py, port::read_media_url(from_python(&value)?))
}

/// `read_video_submission`.
#[pyfunction]
#[pyo3(name = "read_video_submission", signature = (payload))]
fn read_video_submission(py: Python<'_>, payload: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    to_python(py, port::read_video_submission(from_python(&payload)?))
}

/// `read_video_status`.
#[pyfunction]
#[pyo3(name = "read_video_status", signature = (payload))]
fn read_video_status(py: Python<'_>, payload: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    to_python(py, port::read_video_status(from_python(&payload)?))
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(validate_endpoint_url, m)?)?;
    m.add_function(wrap_pyfunction!(create_http_client, m)?)?;
    m.add_function(wrap_pyfunction!(media_format, m)?)?;
    m.add_function(wrap_pyfunction!(validate_upload, m)?)?;
    m.add_function(wrap_pyfunction!(read_limited, m)?)?;
    m.add_function(wrap_pyfunction!(decode_image, m)?)?;
    m.add_function(wrap_pyfunction!(image_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(format_stream_error, m)?)?;
    m.add_function(wrap_pyfunction!(chat_methods, m)?)?;
    m.add_function(wrap_pyfunction!(available_operations, m)?)?;
    m.add_function(wrap_pyfunction!(cloudflare_account_base, m)?)?;
    m.add_function(wrap_pyfunction!(gemini_usage, m)?)?;
    m.add_function(wrap_pyfunction!(gemini_client, m)?)?;
    m.add_function(wrap_pyfunction!(list_gemini_models, m)?)?;
    m.add_function(wrap_pyfunction!(pcm_wave, m)?)?;
    m.add_function(wrap_pyfunction!(validate_request_header, m)?)?;
    m.add_function(wrap_pyfunction!(read_media_url, m)?)?;
    m.add_function(wrap_pyfunction!(read_video_submission, m)?)?;
    m.add_function(wrap_pyfunction!(read_video_status, m)?)?;
    Ok(())
}
