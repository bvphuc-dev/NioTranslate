use crate::settings::AppSettings;
use serde_json::{json, Value};

pub async fn translate(
    settings: &AppSettings,
    text: &str,
    target_override: Option<&str>,
) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Nhập đoạn văn cần dịch trước.".into());
    }
    if settings.api_base_url.is_empty()
        || settings.api_model.is_empty()
        || settings.api_key.is_empty()
    {
        return Err("Hãy cấu hình API tương thích OpenAI trong Cài đặt để bật dịch.".into());
    }
    let target = target_override
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&settings.target_lang);
    let endpoint = format!(
        "{}/chat/completions",
        settings.api_base_url.trim_end_matches('/')
    );
    let body = json!({
        "model": settings.api_model,
        "messages": [
            {"role": "system", "content": format!("Translate the user's text to {target}. Return only the translation, preserving tone and formatting. If already in {target}, return it unchanged.")},
            {"role": "user", "content": text}
        ],
        "temperature": 0.2
    });
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .post(endpoint)
        .bearer_auth(&settings.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|error| format!("Lỗi kết nối dịch vụ: {error}"))?;
    let status = response.status();
    let payload: Value = response
        .json()
        .await
        .map_err(|error| format!("Phản hồi dịch vụ không hợp lệ: {error}"))?;
    if !status.is_success() {
        let message = payload
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("Không rõ lỗi");
        return Err(format!(
            "Dịch vụ trả về HTTP {}: {message}",
            status.as_u16()
        ));
    }
    payload
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "Dịch vụ không trả về bản dịch.".into())
}
