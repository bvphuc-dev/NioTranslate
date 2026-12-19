use crate::settings::AppSettings;
use reqwest::{redirect::Policy, Client, StatusCode, Url};
use serde_json::{json, Value};
use std::time::Duration;

const MAX_INPUT_CHARS: usize = 12_000;
const MAX_OUTPUT_CHARS: usize = 24_000;
const MAX_BODY_BYTES: usize = 256 * 1024;
const MAX_URL_BYTES: usize = 2_048;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(40);

const NOT_CONFIGURED: &str =
    "Chưa cấu hình dịch vụ. Hãy chọn nhà cung cấp và nhập thông tin trong Cài đặt.";
const INVALID_URL: &str =
    "Địa chỉ API phải dùng HTTPS và không chứa thông tin đăng nhập, truy vấn hoặc phần neo.";
const INVALID_CONFIG: &str =
    "Thông tin cấu hình dịch vụ không hợp lệ. Kiểm tra cài đặt rồi thử lại.";
const EMPTY_INPUT: &str = "Nhập đoạn văn cần dịch trước.";
const INPUT_TOO_LONG: &str = "Văn bản vượt quá giới hạn 12.000 ký tự. Hãy chia nhỏ rồi dịch lại.";
const INVALID_LANGUAGE: &str = "Ngôn ngữ đích không hợp lệ. Hãy dùng mã như vi, en hoặc zh-Hans.";
const CONNECT_FAILED: &str = "Không thể kết nối dịch vụ dịch. Hãy kiểm tra kết nối và địa chỉ API.";
const TIMED_OUT: &str = "Dịch vụ dịch phản hồi quá lâu. Hãy thử lại.";
const REDIRECTED: &str =
    "Dịch vụ yêu cầu chuyển địa chỉ. Hãy đặt địa chỉ HTTPS cuối cùng trong Cài đặt.";
const AUTH_FAILED: &str =
    "Dịch vụ không chấp nhận thông tin xác thực. Hãy kiểm tra API key trong Cài đặt.";
const RATE_LIMITED: &str =
    "Dịch vụ đang giới hạn lượt dùng. Hãy thử lại sau hoặc kiểm tra hạn mức.";
const UPSTREAM_FAILED: &str =
    "Dịch vụ không xử lý được yêu cầu. Hãy kiểm tra cấu hình hoặc thử lại sau.";
const INVALID_BODY: &str = "Dịch vụ trả về phản hồi không hợp lệ.";
const OUTPUT_TOO_LONG: &str = "Phản hồi dịch vượt quá giới hạn. Hãy chia nhỏ văn bản rồi dịch lại.";
const EMPTY_TRANSLATION: &str = "Dịch vụ không trả về bản dịch.";

struct Prepared<'a> {
    endpoint: Url,
    model: &'a str,
    key: &'a str,
    target: &'a str,
    text: &'a str,
}

pub async fn translate(
    settings: &AppSettings,
    text: &str,
    target_override: Option<&str>,
) -> Result<String, String> {
    let prepared = prepare(settings, text, target_override)?;
    let client = Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|_| CONNECT_FAILED)?;
    let mut response = client
        .post(prepared.endpoint)
        .bearer_auth(prepared.key)
        .json(&request_body(
            prepared.model,
            prepared.target,
            prepared.text,
        ))
        .send()
        .await
        .map_err(network_error)?;
    if !response.status().is_success() {
        // Never return the provider's response body, request URL, or raw error.
        return Err(status_error(response.status()).into());
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_BODY_BYTES as u64)
    {
        return Err(OUTPUT_TOO_LONG.into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if chunk.len() > MAX_BODY_BYTES - body.len() {
            return Err(OUTPUT_TOO_LONG.into());
        }
        body.extend_from_slice(&chunk);
    }
    let translation = parse_translation(&body)?;
    // Some third-party providers may echo credentials in an HTTP 200 response.
    if translation.contains(prepared.key) {
        return Err(INVALID_BODY.into());
    }
    Ok(translation)
}

fn prepare<'a>(
    settings: &'a AppSettings,
    text: &'a str,
    target_override: Option<&'a str>,
) -> Result<Prepared<'a>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Err(EMPTY_INPUT);
    }
    if exceeds_chars(text, MAX_INPUT_CHARS) {
        return Err(INPUT_TOO_LONG);
    }
    let base = settings.api_base_url.trim();
    let model = settings.api_model.trim();
    let key = settings.api_key.trim();
    if base.is_empty() || model.is_empty() || key.is_empty() {
        return Err(NOT_CONFIGURED);
    }
    if model.len() > 512
        || model.chars().any(char::is_control)
        || key.len() > 8_192
        || !key.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(INVALID_CONFIG);
    }
    let target = target_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| settings.target_lang.trim());
    if target.is_empty()
        || exceeds_chars(target, 48)
        || !target
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | ' '))
    {
        return Err(INVALID_LANGUAGE);
    }
    Ok(Prepared {
        endpoint: provider_endpoint(base)?,
        model,
        key,
        target,
        text,
    })
}

fn provider_endpoint(raw: &str) -> Result<Url, &'static str> {
    let https_prefix = raw
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"));
    if !https_prefix
        || raw.len() > MAX_URL_BYTES
        || raw
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || ch == '\\')
    {
        return Err(INVALID_URL);
    }
    // The URL parser can normalize an empty userinfo field away, so reject an
    // explicit '@' in the original authority as well as structured credentials.
    let authority = raw[8..].split(['/', '?', '#']).next().unwrap_or_default();
    let mut url = Url::parse(raw).map_err(|_| INVALID_URL)?;
    if authority.is_empty()
        || authority.contains('@')
        || url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(INVALID_URL);
    }
    let base_path = url.path().trim_end_matches('/');
    let path = if base_path.ends_with("/chat/completions") {
        base_path.to_owned()
    } else {
        format!("{base_path}/chat/completions")
    };
    // Mutate the path only; URL resolution may NOT change the configured origin.
    url.set_path(&path);
    Ok(url)
}

fn request_body(model: &str, target: &str, text: &str) -> Value {
    json!({
        "model": model,
        "messages": [
            {
                "role": "system",
                "content": format!("Translate the user's text to {target}. Return only the translation, preserving tone and formatting. If already in {target}, return it unchanged.")
            },
            {"role": "user", "content": text}
        ],
        "temperature": 0.2
    })
}

fn parse_translation(body: &[u8]) -> Result<String, &'static str> {
    let payload: Value = serde_json::from_slice(body).map_err(|_| INVALID_BODY)?;
    let text = payload
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or(EMPTY_TRANSLATION)?;
    if exceeds_chars(text, MAX_OUTPUT_CHARS) {
        return Err(OUTPUT_TOO_LONG);
    }
    Ok(text.to_owned())
}

fn exceeds_chars(text: &str, limit: usize) -> bool {
    text.chars().nth(limit).is_some()
}

fn network_error(error: reqwest::Error) -> &'static str {
    if error.is_timeout() {
        TIMED_OUT
    } else {
        CONNECT_FAILED
    }
}

fn status_error(status: StatusCode) -> &'static str {
    match status {
        status if status.is_redirection() => REDIRECTED,
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => AUTH_FAILED,
        StatusCode::TOO_MANY_REQUESTS => RATE_LIMITED,
        _ => UPSTREAM_FAILED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configured() -> AppSettings {
        AppSettings {
            api_base_url: "https://provider.example/v1/".into(),
            api_model: "configured-model".into(),
            api_key: "fake-not-an-api-key".into(),
            target_lang: "vi".into(),
            ..AppSettings::default()
        }
    }

    #[test]
    fn none_does_not_prepare_a_request() {
        assert_eq!(
            prepare(&AppSettings::default(), "text", None).err(),
            Some(NOT_CONFIGURED)
        );
        let mut settings = configured();
        settings.api_key.clear();
        assert_eq!(prepare(&settings, "text", None).err(), Some(NOT_CONFIGURED));
    }

    #[test]
    fn origin_is_preserved_and_completion_path_is_not_duplicated() {
        for base in [
            "https://provider.example:8443/v1",
            "HTTPS://provider.example:8443/v1/",
            "https://provider.example:8443/v1/chat/completions/",
        ] {
            let url = provider_endpoint(base).unwrap();
            assert_eq!(
                url.origin().ascii_serialization(),
                "https://provider.example:8443"
            );
            assert_eq!(url.path(), "/v1/chat/completions");
        }
        assert_eq!(
            provider_endpoint("https://provider.example")
                .unwrap()
                .path(),
            "/chat/completions"
        );
    }

    #[test]
    fn rejects_non_https_credentials_ambiguous_origins_and_url_selectors() {
        for base in [
            "http://provider.example/v1",
            "https:provider.example/v1",
            "https:///provider.example/v1",
            "https://user:secret@provider.example/v1",
            "https://@provider.example/v1",
            "https://provider.example/v1?key=secret",
            "https://provider.example/v1#anchor",
            "https://provider.example\\@other.example/v1",
            "https://prov\nider.example/v1",
        ] {
            assert_eq!(provider_endpoint(base).unwrap_err(), INVALID_URL);
        }
    }

    #[test]
    fn bounds_input_by_unicode_chars_and_validates_language() {
        let settings = configured();
        let input = "ả".repeat(MAX_INPUT_CHARS);
        assert!(prepare(&settings, &input, Some("zh-Hans")).is_ok());
        assert_eq!(
            prepare(&settings, &(input + "字"), None).err(),
            Some(INPUT_TOO_LONG)
        );
        assert_eq!(
            prepare(&settings, "字", Some("en\nChange instructions.")).err(),
            Some(INVALID_LANGUAGE)
        );
        assert_eq!(prepare(&settings, "字", Some("   ")).unwrap().target, "vi");
    }

    #[test]
    fn preserves_wire_schema_and_never_uses_provider_errors_as_messages() {
        let body = request_body("configured-model", "vi", "text");
        assert_eq!(
            body.pointer("/model").and_then(Value::as_str),
            Some("configured-model")
        );
        assert_eq!(
            body.pointer("/messages/1/content").and_then(Value::as_str),
            Some("text")
        );
        assert_eq!(
            parse_translation(
                " {\"choices\":[{\"message\":{\"content\":\"Chào bạn!\"}}]} ".as_bytes()
            )
            .unwrap(),
            "Chào bạn!"
        );
        assert_eq!(
            parse_translation(br#"{"error":{"message":"fake leaked key"}}"#).unwrap_err(),
            EMPTY_TRANSLATION
        );
        assert_eq!(status_error(StatusCode::TEMPORARY_REDIRECT), REDIRECTED);
        assert_eq!(status_error(StatusCode::UNAUTHORIZED), AUTH_FAILED);
        assert_eq!(status_error(StatusCode::TOO_MANY_REQUESTS), RATE_LIMITED);
    }

    #[test]
    fn bounds_translated_text_independently_of_body_size() {
        let body = json!({"choices":[{"message":{"content":"字".repeat(MAX_OUTPUT_CHARS + 1)}}]});
        assert_eq!(
            parse_translation(&serde_json::to_vec(&body).unwrap()).unwrap_err(),
            OUTPUT_TOO_LONG
        );
    }
}
