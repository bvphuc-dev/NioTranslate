//! Prototype transport for a fixed, first-party translation proxy.
//! No provider configuration, provider credentials or provider API protocol.
use crate::settings::AppSettings;
use reqwest::{header, redirect::Policy, Client, StatusCode, Url};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

const BUILD_ORIGIN: Option<&str> = option_env!("NIOTRANSLATE_PUBLIC_PROXY_ORIGIN");
const MAX_REGIONS: usize = 96;
const MAX_INPUT_CHARS: usize = 12_000;
const MAX_OUTPUT_CHARS: usize = 24_000;
const MAX_REQUEST_BYTES: usize = 64 * 1024;
const MAX_REPLY_BYTES: usize = 256 * 1024;

const NO_PROXY: &str = "Bản thử này chưa được kết nối dịch vụ dịch.";
const INVALID_TARGET: &str = "Mã ngôn ngữ không hợp lệ. Hãy dùng dạng vi, en hoặc zh-Hans.";
const INVALID_TEXT: &str = "Không có văn bản hợp lệ để dịch.";
const LONG_INPUT: &str = "Văn bản quá dài. Hãy chia nhỏ rồi dịch lại.";
const BAD_REGIONS: &str = "Có vùng chữ không hợp lệ. Hãy khoanh lại vùng cần dịch.";
const BAD_REPLY: &str = "Dịch vụ trả kết quả không hợp lệ. Hãy thử lại.";
const BAD_REGION_REPLY: &str =
    "Dịch vụ không trả đúng bản dịch cho từng vùng. Ảnh gốc vẫn được giữ.";
const TIMEOUT: &str = "Dịch vụ dịch phản hồi quá lâu. Hãy thử lại.";
const NO_CONNECTION: &str = "Không kết nối được dịch vụ dịch. Hãy kiểm tra mạng rồi thử lại.";
const UNAVAILABLE: &str = "Dịch vụ dịch chưa sẵn sàng. Hãy thử lại sau.";

struct Endpoint {
    url: Url,
    test_http: bool,
}

impl Endpoint {
    fn published(origin: &str) -> Option<Self> {
        if origin.len() > 2048
            || !origin.starts_with("https://")
            || origin
                .bytes()
                .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
        {
            return None;
        }
        let mut url = Url::parse(origin).ok()?;
        let authority = origin.strip_prefix("https://")?.split('/').next()?;
        if authority.contains('@')
            || url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || origin
                .strip_prefix("https://")?
                .trim_end_matches('/')
                .contains('/')
            || origin.ends_with("//")
            || url.port().is_some()
        {
            return None;
        }
        let domain = url.domain()?;
        if !domain.contains('.') || domain.ends_with('.') || domain.ends_with(".localhost") {
            return None;
        }
        url.set_path("/translate");
        Some(Self {
            url,
            test_http: false,
        })
    }

    #[cfg(test)]
    fn loopback(port: u16) -> Self {
        Self {
            url: Url::parse(&format!("http://127.0.0.1:{port}/translate")).unwrap(),
            test_http: true,
        }
    }
}

fn configured_endpoint() -> Result<Endpoint, &'static str> {
    BUILD_ORIGIN.and_then(Endpoint::published).ok_or(NO_PROXY)
}

pub(crate) fn configuration_issue() -> Option<&'static str> {
    configured_endpoint().err()
}

#[derive(Serialize)]
struct TextRequest<'a> {
    text: &'a str,
    target: &'a str,
}

#[derive(Clone, Copy, Serialize)]
pub struct RegionInput<'a> {
    pub id: u32,
    pub text: &'a str,
}

#[derive(Serialize)]
struct RegionsRequest<'a> {
    regions: &'a [RegionInput<'a>],
    target: &'a str,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextReply {
    text: String,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RegionTranslation {
    pub id: u32,
    pub text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegionsReply {
    regions: Vec<RegionTranslation>,
}

pub async fn translate(
    settings: &AppSettings,
    text: &str,
    target_override: Option<&str>,
) -> Result<String, String> {
    let target = target(settings, target_override)?;
    let text = text.trim();
    if text.is_empty() || has_controls(text) {
        return Err(INVALID_TEXT.into());
    }
    if text.chars().nth(MAX_INPUT_CHARS).is_some() {
        return Err(LONG_INPUT.into());
    }
    let body = post(
        configured_endpoint()?,
        &TextRequest {
            text,
            target: &target,
        },
    )
    .await?;
    let reply: TextReply = serde_json::from_slice(&body).map_err(|_| BAD_REPLY)?;
    if !valid_reply_text(&reply.text) || reply.text.chars().nth(MAX_OUTPUT_CHARS).is_some() {
        return Err(BAD_REPLY.into());
    }
    Ok(reply.text.trim().into())
}

pub async fn translate_regions(
    settings: &AppSettings,
    regions: &[RegionInput<'_>],
    target_override: Option<&str>,
) -> Result<Vec<RegionTranslation>, String> {
    validate_regions(regions)?;
    let target = target(settings, target_override)?;
    let body = post(
        configured_endpoint()?,
        &RegionsRequest {
            regions,
            target: &target,
        },
    )
    .await?;
    Ok(parse_regions(&body, regions)?)
}

fn target(settings: &AppSettings, value: Option<&str>) -> Result<String, &'static str> {
    normalize_target(
        value
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&settings.target_lang),
    )
}

pub(crate) fn normalize_target(raw: &str) -> Result<String, &'static str> {
    let raw = raw.trim();
    if raw.len() > 96 {
        return Err(INVALID_TARGET);
    }
    let normalized = match raw.to_lowercase().as_str() {
        "tiếng việt" | "vietnamese" => "vi".to_owned(),
        "tiếng anh" | "english" => "en".to_owned(),
        _ => raw.replace('_', "-"),
    };
    let mut parts = normalized.split('-');
    let base = parts.next().unwrap_or("");
    if normalized.len() > 35
        || !(2..=3).contains(&base.len())
        || !base.bytes().all(|c| c.is_ascii_alphabetic())
    {
        return Err(INVALID_TARGET);
    }
    for (i, part) in parts.enumerate() {
        if i >= 4
            || !(2..=8).contains(&part.len())
            || !part.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(INVALID_TARGET);
        }
    }
    Ok(normalized)
}

fn has_controls(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}

fn valid_reply_text(text: &str) -> bool {
    !text.trim().is_empty() && !has_controls(text)
}

fn validate_regions(regions: &[RegionInput<'_>]) -> Result<(), &'static str> {
    if regions.is_empty() || regions.len() > MAX_REGIONS {
        return Err(BAD_REGIONS);
    }
    let mut ids = HashSet::with_capacity(regions.len());
    let mut remaining = MAX_INPUT_CHARS;
    for r in regions {
        if !ids.insert(r.id) || r.text.trim().is_empty() || has_controls(r.text) {
            return Err(BAD_REGIONS);
        }
        let count = r.text.chars().take(remaining + 1).count();
        if count > remaining {
            return Err(LONG_INPUT);
        }
        remaining -= count;
    }
    Ok(())
}

fn parse_regions(
    body: &[u8],
    input: &[RegionInput<'_>],
) -> Result<Vec<RegionTranslation>, &'static str> {
    let reply: RegionsReply = serde_json::from_slice(body).map_err(|_| BAD_REGION_REPLY)?;
    if reply.regions.len() != input.len() {
        return Err(BAD_REGION_REPLY);
    }
    let mut output = HashMap::with_capacity(input.len());
    let mut remaining = MAX_OUTPUT_CHARS;
    for region in reply.regions {
        if !valid_reply_text(&region.text) {
            return Err(BAD_REGION_REPLY);
        }
        let count = region.text.chars().take(remaining + 1).count();
        if count > remaining || output.insert(region.id, region).is_some() {
            return Err(BAD_REGION_REPLY);
        }
        remaining -= count;
    }
    input
        .iter()
        .map(|r| output.remove(&r.id).ok_or(BAD_REGION_REPLY))
        .collect()
}

async fn post(endpoint: Endpoint, payload: &impl Serialize) -> Result<Vec<u8>, &'static str> {
    let bytes = serde_json::to_vec(payload).map_err(|_| INVALID_TEXT)?;
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err(LONG_INPUT);
    }
    let client = Client::builder()
        .https_only(!endpoint.test_http)
        .no_proxy()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(40))
        .build()
        .map_err(|_| NO_CONNECTION)?;
    let mut response = client
        .post(endpoint.url)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .body(bytes)
        .send()
        .await
        .map_err(network_error)?;
    if response.status() != StatusCode::OK {
        return Err(status_error(response.status()));
    }
    if !response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(BAD_REPLY);
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_REPLY_BYTES as u64)
    {
        return Err(BAD_REPLY);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if chunk.len() > MAX_REPLY_BYTES - body.len() {
            return Err(BAD_REPLY);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn network_error(error: reqwest::Error) -> &'static str {
    if error.is_timeout() {
        TIMEOUT
    } else {
        NO_CONNECTION
    }
}

fn status_error(status: StatusCode) -> &'static str {
    // Only local, neutral messages: never surface a backend's raw error (or URL).
    match status {
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => TIMEOUT,
        StatusCode::PAYLOAD_TOO_LARGE => LONG_INPUT,
        StatusCode::BAD_REQUEST => INVALID_TEXT,
        StatusCode::TOO_MANY_REQUESTS => "Dịch vụ đang bận. Hãy thử lại sau.",
        _ => UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpListener},
        thread,
        time::Instant,
    };

    #[test]
    fn configured_origin_is_scheme_path_and_credential_pinned() {
        let endpoint = Endpoint::published("https://demo.example.test").unwrap();
        assert_eq!(endpoint.url.as_str(), "https://demo.example.test/translate");
        assert!(Endpoint::published("https://demo.example.test/").is_some());
        for raw in [
            "http://demo.example.test",
            "https://demo.example.test/api",
            "https://demo.example.test//",
            "https://demo.example.test/?debug=1",
            "https://demo.example.test#frag",
            "https://demo.example.test:8888",
            "https://user@demo.example.test",
            "https://@demo.example.test",
            "https://127.0.0.1",
            "https://[::1]",
            "https://sub.localhost",
            " https://demo.example.test",
            "https://demo.example.test\\",
        ] {
            assert!(Endpoint::published(raw).is_none(), "{raw}");
        }
    }

    #[test]
    fn target_codes_match_proxy_contract_and_vietnamese_label() {
        assert_eq!(normalize_target(" Tiếng Việt ").unwrap(), "vi");
        assert_eq!(normalize_target("zh_Hans").unwrap(), "zh-Hans");
        assert!(normalize_target("sr-Latn-RS").is_ok());
        for invalid in [
            "",
            "v",
            "english phrase",
            "en-us-x",
            "vi--VN",
            "abcd",
            "vi-abcdefghi",
        ] {
            assert!(normalize_target(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn validates_unique_ids_controls_and_replies_before_applying_overlays() {
        let input = [
            RegionInput {
                id: 0,
                text: "先别开怪",
            },
            RegionInput {
                id: 9,
                text: "掉率 +12.5%",
            },
        ];
        assert!(validate_regions(&input).is_ok());
        assert!(validate_regions(&[input[0], input[0]]).is_err());
        assert!(validate_regions(&[RegionInput {
            id: 1,
            text: "bad\u{0000}"
        }])
        .is_err());
        let long = "中".repeat(MAX_INPUT_CHARS + 1);
        assert_eq!(
            validate_regions(&[RegionInput { id: 1, text: &long }]),
            Err(LONG_INPUT)
        );

        let ok = br#"{"regions":[{"id":9,"text":"Rate +12.5%"},{"id":0,"text":"Don't pull yet"}]}"#;
        let out = parse_regions(ok, &input).unwrap();
        assert_eq!(out.iter().map(|r| r.id).collect::<Vec<_>>(), [0, 9]);
        assert_eq!(out[1].text, "Rate +12.5%");
        for bad in [
            br#"{"regions":[{"id":1,"text":"unexpected id"},{"id":9,"text":"not all expected"}]}"#
                .as_slice(),
            br#"{"regions":[{"id":0,"text":"duplicate"},{"id":0,"text":"duplicate"}]}"#,
            br#"{"regions":[{"id":0,"text":"only one instead of two"}]}"#,
            br#"{"regions":[{"id":0,"text":"one","key":"no field"},{"id":9,"text":"two"}]}"#,
            br#"{"regions":[{"id":0,"text":"\u0000"},{"id":9,"text":"two"}]}"#,
        ] {
            assert_eq!(parse_regions(bad, &input), Err(BAD_REGION_REPLY));
        }
        assert!(
            serde_json::from_slice::<TextReply>(br#"{"text":"ok","provider":"not allowed"}"#)
                .is_err()
        );
    }

    fn run_mock(
        payload: &impl Serialize,
        status: &str,
        extra_headers: &str,
        response: &str,
    ) -> (Result<Vec<u8>, &'static str>, String, serde_json::Value) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let endpoint = Endpoint::loopback(listener.local_addr().unwrap().port());
        listener.set_nonblocking(true).unwrap();
        let response=format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{response}",
            response.len(),
        );
        let server = thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(4);
            let mut peer = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(err)
                        if err.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < until =>
                    {
                        thread::sleep(Duration::from_millis(8))
                    }
                    _ => panic!("loopback mock did not receive request"),
                }
            };
            peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            let mut headers = Vec::new();
            while !headers.ends_with(b"\r\n\r\n") {
                assert!(headers.len() < 8192);
                let mut byte = [0];
                peer.read_exact(&mut byte).unwrap();
                headers.push(byte[0]);
            }
            let headers = String::from_utf8(headers).unwrap();
            let length = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            assert!(length <= MAX_REQUEST_BYTES);
            let mut body = vec![0; length];
            peer.read_exact(&mut body).unwrap();
            peer.write_all(response.as_bytes()).unwrap();
            (headers, serde_json::from_slice(&body).unwrap())
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let response = rt.block_on(post(endpoint, payload));
        let (headers, body) = server.join().unwrap();
        (response, headers, body)
    }

    #[test]
    fn unconfigured_build_returns_before_network_for_both_modes() {
        if BUILD_ORIGIN.is_some() {
            // Never connect to a compile-time endpoint from a unit test.
            return;
        }
        assert_eq!(configuration_issue(), Some(NO_PROXY));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let settings = AppSettings::default();
        assert_eq!(
            runtime.block_on(translate(&settings, "明天见", Some("vi"))),
            Err(NO_PROXY.to_owned())
        );
        let regions = [RegionInput {
            id: 7,
            text: "明天见",
        }];
        assert_eq!(
            runtime.block_on(translate_regions(&settings, &regions, Some("vi"))),
            Err(NO_PROXY.to_owned())
        );
    }
    #[test]
    fn exact_wire_schema_no_auth_plus_safe_errors_against_loopback_only() {
        let (answer, headers, body) = run_mock(
            &TextRequest {
                text: "明天见！",
                target: "vi",
            },
            "200 OK",
            "",
            "{\"text\":\"Hẹn gặp lại ngày mai!\"}",
        );
        assert!(headers.starts_with("POST /translate HTTP/1.1\r\n"));
        assert!(!headers.to_ascii_lowercase().contains("authorization:"));
        assert!(!headers.to_ascii_lowercase().contains("cookie:"));
        assert_eq!(body, json!({"text":"明天见！","target":"vi"}));
        let answer: TextReply = serde_json::from_slice(&answer.unwrap()).unwrap();
        assert_eq!(answer.text, "Hẹn gặp lại ngày mai!");

        let input = [RegionInput {
            id: 0,
            text: "掉率 +12.5%",
        }];
        let (answer, headers, body) = run_mock(
            &RegionsRequest {
                regions: &input,
                target: "vi",
            },
            "200 OK",
            "",
            "{\"regions\":[{\"id\":0,\"text\":\"Tỉ lệ rơi +12.5%\"}]}",
        );
        assert!(headers.starts_with("POST /translate HTTP/1.1\r\n"));
        assert!(!headers.to_ascii_lowercase().contains("authorization:"));
        assert_eq!(
            body,
            json!({"regions":[{"id":0,"text":"掉率 +12.5%"}],"target":"vi"})
        );
        assert_eq!(
            parse_regions(&answer.unwrap(), &input).unwrap()[0].text,
            "Tỉ lệ rơi +12.5%"
        );

        // Use only loopback even in this deliberately blocked redirect test.
        let (answer, _, _) = run_mock(
            &TextRequest {
                text: "只看本机",
                target: "vi",
            },
            "302 Found",
            "Location: http://127.0.0.1:1/translate\r\n",
            "{}",
        );
        assert_eq!(answer, Err(UNAVAILABLE));
        let (answer, _, _) = run_mock(
            &TextRequest {
                text: "只看本机",
                target: "vi",
            },
            "503 Service Unavailable",
            "",
            r#"{"error":{"code":"provider_disabled","detail":"unsafe internals ignored"}}"#,
        );
        assert_eq!(answer, Err(UNAVAILABLE));
    }
}
