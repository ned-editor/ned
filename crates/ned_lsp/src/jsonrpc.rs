//! JSON-RPC 2.0 specification data types and stdio framing.
//!
//! Implements the `Content-Length` framed message transport used by LSP over
//! stdio, plus request/response/notification message types.

use std::fmt;
use std::io::{self, BufRead};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Standard JSON-RPC error codes.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum error_code {
    /// Invalid JSON was received by the server (-32700).
    parse_error,
    /// The JSON sent is not a valid Request object (-32600).
    invalid_request,
    /// The method does not exist or is not available (-32601).
    method_not_found,
    /// Invalid method parameters (-32602).
    invalid_params,
    /// Internal JSON-RPC error (-32603).
    internal_error,
    /// Implementation-defined server error.
    server_error(i64),
}

impl error_code {
    /// Returns the raw integer code.
    #[must_use]
    pub const fn code(&self) -> i64 {
        match *self {
            Self::parse_error => -32700,
            Self::invalid_request => -32600,
            Self::method_not_found => -32601,
            Self::invalid_params => -32602,
            Self::internal_error => -32603,
            Self::server_error(code) => code,
        }
    }
}

impl From<i64> for error_code {
    fn from(code: i64) -> Self {
        match code {
            -32700 => Self::parse_error,
            -32600 => Self::invalid_request,
            -32601 => Self::method_not_found,
            -32602 => Self::invalid_params,
            -32603 => Self::internal_error,
            other => Self::server_error(other),
        }
    }
}

impl<'de> Deserialize<'de> for error_code {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let code: i64 = Deserialize::deserialize(deserializer)?;
        Ok(Self::from(code))
    }
}

impl Serialize for error_code {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_i64(self.code())
    }
}

/// JSON-RPC 2.0 error object.
#[derive(Debug, PartialEq, Eq, Clone, Serialize, Deserialize)]
pub struct rpc_error {
    /// Error code.
    pub code: error_code,
    /// Short description of the error.
    pub message: String,
    /// Optional additional structured details.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl fmt::Display for rpc_error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JSON-RPC error {}: {}", self.code.code(), self.message)
    }
}

impl std::error::Error for rpc_error {}

/// Incoming JSON-RPC message parsed from the server.
#[derive(Debug, Clone)]
pub enum incoming_message {
    /// A response to a previously sent request.
    response(response),
    /// A notification from the server (no response expected).
    notification(notification),
    /// A request from the server to the client (rarely used).
    request(request),
}

impl incoming_message {
    /// Returns true if this is a response message.
    #[must_use]
    pub fn is_response(&self) -> bool {
        matches!(self, Self::response(_))
    }

    /// Returns true if this is a notification message.
    #[must_use]
    pub fn is_notification(&self) -> bool {
        matches!(self, Self::notification(_))
    }
}

/// A JSON-RPC 2.0 request object.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct request {
    /// JSON-RPC version ("2.0").
    pub jsonrpc: String,
    /// Method name.
    pub method: String,
    /// Request parameters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    /// Unique request identifier.
    pub id: u64,
}

/// A JSON-RPC 2.0 response object.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct response {
    /// JSON-RPC version ("2.0").
    pub jsonrpc: String,
    /// Result value (present on success).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Error information (present on failure).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<rpc_error>,
    /// Request identifier this response corresponds to.
    pub id: u64,
}

/// A JSON-RPC 2.0 notification object.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct notification {
    /// JSON-RPC version ("2.0").
    pub jsonrpc: String,
    /// Method name.
    pub method: String,
    /// Notification parameters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl request {
    /// Creates a new JSON-RPC request with the given id, method, and optional params.
    #[must_use]
    pub fn new(id: u64, method: &str, params: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            method: method.to_string(),
            params,
            id,
        }
    }
}

impl notification {
    /// Creates a new JSON-RPC notification with the given method and optional params.
    #[must_use]
    pub fn new(method: &str, params: Option<Value>) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            method: method.to_string(),
            params,
        }
    }
}

/// Encodes a serializable message into LSP-framed bytes (`Content-Length: N\r\n\r\n<body>`).
///
/// # Errors
///
/// Returns an `io::Error` if serialization fails.
pub fn encode_payload<T: Serialize>(msg: &T) -> io::Result<Vec<u8>> {
    let body = serde_json::to_vec(msg).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("failed to serialize JSON-RPC payload: {e}"),
        )
    })?;
    let header = format!("Content-Length: {}\r\n\r\n", body.len());
    let mut bytes = header.into_bytes();
    bytes.extend_from_slice(&body);
    Ok(bytes)
}

/// Reads a single framed JSON-RPC message from a buffered reader.
///
/// Returns `Ok(None)` when the stream reaches EOF.
///
/// # Errors
///
/// Returns an `io::Error` if the frame header is malformed or the body is invalid UTF-8/JSON.
pub fn read_message<R: BufRead>(reader: &mut R) -> io::Result<Option<incoming_message>> {
    // Read headers until blank line
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(|e| {
            io::Error::other(format!("failed to read header: {e}"))
        })?;
        if n == 0 {
            return Ok(None); // EOF
        }
        let line = line.trim_end_matches(&['\r', '\n'][..]);
        if line.is_empty() {
            break;
        }
        if let Some(rest) = line.strip_prefix("Content-Length:") {
            if let Ok(len) = rest.trim().parse::<usize>() {
                content_length = Some(len);
            }
        }
    }

    let Some(len) = content_length else {
        return Ok(None);
    };

    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).map_err(|e| {
        io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!("failed to read message body: {e}"),
        )
    })?;

    let text = std::str::from_utf8(&body).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message body is not valid UTF-8: {e}"),
        )
    })?;

    let parsed: Value = serde_json::from_str(text).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("message body is not valid JSON: {e}"),
        )
    })?;

    Ok(Some(parse_incoming_message(&parsed)))
}

/// Parses a parsed JSON value into an incoming message variant.
fn parse_incoming_message(value: &Value) -> incoming_message {
    let id = value.get("id").and_then(Value::as_u64);
    let method = value.get("method").and_then(Value::as_str);

    match (id, method) {
        (Some(req_id), Some(method)) => {
            // Has both id and method: could be a request from server
            let params = value.get("params").cloned();
            incoming_message::request(request {
                jsonrpc: value.get("jsonrpc").and_then(Value::as_str).unwrap_or("2.0").to_string(),
                method: method.to_string(),
                params,
                id: req_id,
            })
        }
        (Some(req_id), None) => {
            // Has id, no method: response
            incoming_message::response(response {
                jsonrpc: value.get("jsonrpc").and_then(Value::as_str).unwrap_or("2.0").to_string(),
                result: value.get("result").cloned(),
                error: value.get("error").and_then(|v| serde_json::from_value::<rpc_error>(v.clone()).ok()),
                id: req_id,
            })
        }
        (None, Some(method)) => {
            // No id, has method: notification
            incoming_message::notification(notification {
                jsonrpc: value.get("jsonrpc").and_then(Value::as_str).unwrap_or("2.0").to_string(),
                method: method.to_string(),
                params: value.get("params").cloned(),
            })
        }
        (None, None) => {
            // Unrecognized; treat as notification with empty method
            incoming_message::notification(notification {
                jsonrpc: value.get("jsonrpc").and_then(Value::as_str).unwrap_or("2.0").to_string(),
                method: String::new(),
                params: None,
            })
        }
    }
}
