use doc_api::{resolve_auth_storage_dir, write_private_json};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_HTTP_BODY: usize = 64 * 1024 * 1024;
const MAX_HTTP_HEADERS: usize = 64 * 1024;
const PAIR_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
struct Endpoint {
    host: String,
    host_header: String,
    port: u16,
    base_path: String,
}

impl Endpoint {
    fn parse(url: &str) -> Result<Self, String> {
        let rest = url.strip_prefix("http://").ok_or("仅支持 http:// 桌面服务地址")?;
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        if authority.is_empty() || authority.contains('@') || authority.chars().any(char::is_whitespace)
            || path.contains(['?', '#', '\r', '\n']) {
            return Err("桌面服务地址无效".into());
        }
        let (host, port) = if let Some(ipv6) = authority.strip_prefix('[') {
            let (host, tail) = ipv6.split_once(']').ok_or("IPv6 地址无效")?;
            let port = if tail.is_empty() { 80 } else { tail.strip_prefix(':').ok_or("端口无效")?.parse().map_err(|_| "端口无效")? };
            (host.to_string(), port)
        } else if let Some((host, port)) = authority.rsplit_once(':') {
            if host.contains(':') { return Err("IPv6 地址需要使用方括号".into()); }
            (host.to_string(), port.parse().map_err(|_| "端口无效")?)
        } else { (authority.to_string(), 80) };
        if host.is_empty() || port == 0 { return Err("桌面服务地址无效".into()); }
        let mut base_path = if path.is_empty() { String::new() } else { format!("/{}", path.trim_end_matches('/')) };
        if base_path.ends_with("/mcp") { base_path.truncate(base_path.len() - 4); }
        Ok(Self { host, host_header: authority.to_string(), port, base_path })
    }

    fn post(&self, path: &str, body: &Value, token: Option<&str>, timeout: Duration) -> Result<HttpResponse, String> {
        let addresses = (self.host.as_str(), self.port).to_socket_addrs().map_err(|e| format!("解析桌面服务地址失败: {e}"))?;
        let mut stream = None;
        for address in addresses {
            if let Ok(connection) = TcpStream::connect_timeout(&address, timeout.min(Duration::from_secs(4))) {
                stream = Some(connection);
                break;
            }
        }
        let mut stream = stream.ok_or_else(|| "无法连接 Json2docx 桌面程序，请确认程序已启动".to_string())?;
        stream.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
        stream.set_write_timeout(Some(timeout)).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec(body).map_err(|e| e.to_string())?;
        let mut headers = format!("POST {}{} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n", self.base_path, path, self.host_header, bytes.len());
        if let Some(token) = token {
            if token.is_empty() || token.chars().any(|c| c.is_control() || c.is_whitespace()) { return Err("本地 Agent 令牌无效".into()); }
            headers.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        headers.push_str("\r\n");
        stream.write_all(headers.as_bytes()).and_then(|_| stream.write_all(&bytes)).map_err(|e| format!("发送桌面请求失败: {e}"))?;
        read_http_response(BufReader::new(stream)).map_err(|e| format!("读取桌面响应失败: {e}"))
    }
}

struct HttpResponse { status: u16, body: Vec<u8> }

fn read_line_limited<R: BufRead>(reader: &mut R, total: &mut usize) -> io::Result<String> {
    let mut line = String::new();
    let read = reader.take((MAX_HTTP_HEADERS + 1) as u64).read_line(&mut line)?;
    *total = total.saturating_add(read);
    if read == 0 || *total > MAX_HTTP_HEADERS || !line.ends_with("\r\n") {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "HTTP 响应头无效或过长"));
    }
    Ok(line)
}

fn read_http_response<R: BufRead>(mut reader: R) -> io::Result<HttpResponse> {
    let mut header_bytes = 0;
    let status_line = read_line_limited(&mut reader, &mut header_bytes)?;
    let mut status_parts = status_line.split_whitespace();
    let version = status_parts.next().unwrap_or("");
    if version != "HTTP/1.1" && version != "HTTP/1.0" { return Err(io::Error::new(io::ErrorKind::InvalidData, "HTTP 版本无效")); }
    let status: u16 = status_parts.next().unwrap_or("").parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "HTTP 状态无效"))?;
    let mut length = None;
    let mut chunked = false;
    loop {
        let line = read_line_limited(&mut reader, &mut header_bytes)?;
        if line == "\r\n" { break; }
        let (name, value) = line.trim_end_matches("\r\n").split_once(':').ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "HTTP 响应头无效"))?;
        if name.eq_ignore_ascii_case("content-length") {
            let parsed: usize = value.trim().parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Content-Length 无效"))?;
            if length.is_some_and(|previous| previous != parsed) { return Err(io::Error::new(io::ErrorKind::InvalidData, "Content-Length 冲突")); }
            length = Some(parsed);
        }
        if name.eq_ignore_ascii_case("transfer-encoding") {
            if !value.trim().eq_ignore_ascii_case("chunked") { return Err(io::Error::new(io::ErrorKind::InvalidData, "不支持的 Transfer-Encoding")); }
            chunked = true;
        }
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            let line = read_line_limited(&mut reader, &mut header_bytes)?;
            let size = usize::from_str_radix(line.trim().split(';').next().unwrap_or(""), 16)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "HTTP chunk 长度无效"))?;
            if size == 0 {
                loop { if read_line_limited(&mut reader, &mut header_bytes)? == "\r\n" { break; } }
                break;
            }
            if size > MAX_HTTP_BODY.saturating_sub(body.len()) { return Err(io::Error::new(io::ErrorKind::InvalidData, "HTTP 响应过大")); }
            let start = body.len();
            body.resize(start + size, 0);
            reader.read_exact(&mut body[start..])?;
            let mut crlf = [0; 2];
            reader.read_exact(&mut crlf)?;
            if crlf != *b"\r\n" { return Err(io::Error::new(io::ErrorKind::InvalidData, "HTTP chunk 结尾无效")); }
        }
    } else if let Some(size) = length {
        if size > MAX_HTTP_BODY { return Err(io::Error::new(io::ErrorKind::InvalidData, "HTTP 响应过大")); }
        body.resize(size, 0);
        reader.read_exact(&mut body)?;
    } else {
        reader.take((MAX_HTTP_BODY + 1) as u64).read_to_end(&mut body)?;
        if body.len() > MAX_HTTP_BODY { return Err(io::Error::new(io::ErrorKind::InvalidData, "HTTP 响应过大")); }
    }
    Ok(HttpResponse { status, body })
}

fn read_tokens(path: &Path) -> io::Result<HashMap<String, String>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(e) => Err(e),
    }
}

struct Bridge {
    dir: PathBuf,
    client_name: String,
    tokens: HashMap<String, String>,
    token: Option<String>,
    can_save: bool,
    url_override: Option<String>,
}

impl Bridge {
    fn new(dir: PathBuf, client_name: String, url_override: Option<String>) -> Self {
        let (tokens, can_save) = match read_tokens(&dir.join("mcp-client-token.json")) {
            Ok(tokens) => (tokens, true),
            Err(e) => { eprintln!("读取 MCP 令牌文件失败: {e}"); (HashMap::new(), false) }
        };
        let token = tokens.get(&client_name).cloned();
        Self { dir, client_name, tokens, token, can_save, url_override }
    }

    fn endpoint(&self) -> Result<Endpoint, String> {
        let runtime_url = || -> Option<String> {
            let data = fs::read(self.dir.join("runtime.json")).ok()?;
            serde_json::from_slice::<Value>(&data).ok()?.get("url")?.as_str().map(str::to_owned)
        };
        Endpoint::parse(&self.url_override.clone().or_else(runtime_url).unwrap_or_else(|| "http://127.0.0.1:17890".into()))
    }

    fn save_tokens(&self) {
        if self.can_save {
            if let Err(e) = write_private_json(&self.dir.join("mcp-client-token.json"), &self.tokens) {
                eprintln!("保存 MCP 令牌失败，本次连接仍可使用: {e}");
            }
        }
    }

    fn pair(&mut self, endpoint: &Endpoint) -> Result<(), String> {
        let deadline = Instant::now() + PAIR_TIMEOUT;
        let response = endpoint.post("/api/pair", &json!({"client_name":self.client_name}), None, Duration::from_secs(10))?;
        if response.status != 200 { return Err(format!("无法发起配对 (HTTP {})", response.status)); }
        let response: Value = serde_json::from_slice(&response.body).map_err(|_| "配对响应格式无效")?;
        let id = response.get("pair_id").and_then(Value::as_str).filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).ok_or("配对编号无效")?;
        let secret = response.get("poll_secret").and_then(Value::as_str).ok_or("配对密钥无效")?;
        eprintln!("等待在 Json2docx 窗口中确认连接授权...");
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Err("配对已超时，请重新发起请求".into()); }
            std::thread::sleep(remaining.min(Duration::from_millis(700)));
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() { return Err("配对已超时，请重新发起请求".into()); }
            let response = endpoint.post(&format!("/api/pair/{id}/poll"), &json!({"poll_secret":secret}), None, remaining.min(Duration::from_secs(5)))?;
            if response.status != 200 { return Err(format!("配对查询失败 (HTTP {})", response.status)); }
            let result: Value = serde_json::from_slice(&response.body).map_err(|_| "配对查询响应格式无效")?;
            match result.get("status").and_then(Value::as_str) {
                Some("pending") => continue,
                Some("denied") => return Err("连接授权已被拒绝".into()),
                Some("expired") => return Err("配对请求已过期".into()),
                Some("approved") => {
                    let token = result.get("token").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("授权令牌已领取或响应无效，请重新配对")?.to_string();
                    let remembered = result.get("remembered").and_then(Value::as_bool).ok_or("授权响应缺少记住状态")?;
                    self.token = Some(token.clone());
                    if remembered {
                        self.tokens.insert(self.client_name.clone(), token);
                        self.save_tokens();
                    }
                    return Ok(());
                }
                _ => return Err("配对状态无效".into()),
            }
        }
    }

    fn forward(&mut self, request: &Value) -> Result<Option<Value>, String> {
        let endpoint = self.endpoint()?;
        if self.token.is_none() { self.pair(&endpoint)?; }
        let mut response = endpoint.post("/mcp", request, self.token.as_deref(), Duration::from_secs(300))?;
        if response.status == 401 {
            self.token = None;
            if self.tokens.remove(&self.client_name).is_some() { self.save_tokens(); }
            self.pair(&endpoint)?;
            response = endpoint.post("/mcp", request, self.token.as_deref(), Duration::from_secs(300))?;
        }
        if !(200..300).contains(&response.status) { return Err(format!("MCP 请求失败 (HTTP {})", response.status)); }
        if response.body.is_empty() { return Ok(None); }
        serde_json::from_slice(&response.body).map(Some).map_err(|e| format!("MCP 响应不是有效 JSON: {e}"))
    }

    fn handle_line(&mut self, line: &str) -> Option<Value> {
        let request: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => return Some(rpc_error(Value::Null, -32700, "JSON 解析失败")),
        };
        let Some(object) = request.as_object() else { return Some(rpc_error(Value::Null, -32600, "JSON-RPC 请求无效")); };
        let id = object.get("id").cloned();
        let result = self.forward(&request);
        match (id, result) {
            (None, Ok(_)) => None,
            (None, Err(error)) => { eprintln!("MCP 通知发送失败: {error}"); None }
            (Some(id), Ok(Some(response))) if response.get("id") == Some(&id) => Some(response),
            (Some(id), Ok(_)) => Some(rpc_error(id, -32000, "桌面服务未返回匹配的 MCP 响应")),
            (Some(id), Err(error)) => Some(rpc_error(id, -32000, &error)),
        }
    }
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "error":{"code":code, "message":message}})
}

fn main() {
    let raw_name = std::env::var("JSON2DOCX_CLIENT_NAME").unwrap_or_else(|_| "本地 MCP Agent".into());
    let name: String = raw_name.trim().chars().filter(|c| !c.is_control()).take(64).collect();
    let name = if name.trim().is_empty() { "本地 MCP Agent".to_string() } else { name };
    let mut bridge = Bridge::new(resolve_auth_storage_dir(), name, std::env::var("JSON2DOCX_MCP_URL").ok().filter(|s| !s.is_empty()));
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    for line in stdin.lock().lines() {
        let line = match line { Ok(line) => line, Err(e) => { eprintln!("读取 MCP 请求失败: {e}"); break; } };
        if let Some(response) = bridge.handle_line(&line) {
            if writeln!(output, "{response}").and_then(|_| output.flush()).is_err() { break; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn content_length_and_chunked_decode_utf8_bytes() {
        let text = "{\"message\":\"连接成功\"}";
        let response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{text}", text.len());
        assert_eq!(read_http_response(Cursor::new(response)).unwrap().body, text.as_bytes());
        let bytes = text.as_bytes();
        let mut chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for chunk in bytes.chunks(2) {
            chunked.extend(format!("{:x};ext=1\r\n", chunk.len()).as_bytes());
            chunked.extend(chunk);
            chunked.extend(b"\r\n");
        }
        chunked.extend(b"0\r\nX-Test: yes\r\n\r\n");
        let decoded = read_http_response(Cursor::new(chunked)).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&decoded.body).unwrap()["message"], "连接成功");
    }

    #[test]
    fn endpoint_supports_mcp_suffix_and_ipv6() {
        let endpoint = Endpoint::parse("http://127.0.0.1:17890/mcp").unwrap();
        assert_eq!(endpoint.base_path, "");
        assert_eq!(endpoint.port, 17890);
        assert_eq!(Endpoint::parse("http://[::1]:1234/api/mcp").unwrap().base_path, "/api");
        assert!(Endpoint::parse("https://localhost/mcp").is_err());
    }
}
