//! A model can select verified statements. No free-form model text is displayed.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OpportunityExplanation {
    pub reasons: Vec<String>,
    pub risks: Vec<String>,
    pub costs: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, utoipa::ToSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PortfolioExplanation {
    pub valuation: Vec<String>,
    pub limitations: Vec<String>,
}
fn subset(v: &[String], facts: &[String]) -> bool {
    (facts.is_empty() == v.is_empty()) && v.len() <= facts.len() && v.iter().all(|s| facts.contains(s))
}
pub trait Verified: serde::de::DeserializeOwned + Serialize {
    fn supported(&self, pack: &Self) -> bool;
}
impl Verified for OpportunityExplanation {
    fn supported(&self, p: &Self) -> bool {
        subset(&self.reasons, &p.reasons) && self.risks == p.risks && self.costs == p.costs
    }
}
impl Verified for PortfolioExplanation {
    fn supported(&self, p: &Self) -> bool {
        subset(&self.valuation, &p.valuation) && self.limitations == p.limitations
    }
}
/// Build a chat-completions request without credentials or an endpoint.
pub fn chat_body<T: Verified>(model: &str, pack: &T) -> serde_json::Result<serde_json::Value> {
    const TASK: &str = "Return one JSON object with the same keys and string arrays as the input. \
        Copy all arrays exactly, except that you may select a nonempty subset of reasons or valuation if present. \
        Never change any text or omit any risk, cost or limitation. Output raw JSON only. \
        No markdown or code fences. Start with { and end with }.";
    Ok(serde_json::json!({
        "model": model,
        "temperature": 0,
        "response_format": {"type": "json_object"},
        "messages": [
            {"role":"system","content":TASK},
            {"role":"user","content":serde_json::to_string(pack)?}
        ]
    }))
}

fn validated<T: Verified>(response: &serde_json::Value, pack: &T) -> Option<T> {
    let choice = &response["choices"][0];
    if choice["finish_reason"] != "stop" || !choice["message"]["refusal"].is_null() {
        return None;
    }
    let candidate = serde_json::from_str::<T>(choice["message"]["content"].as_str()?).ok()?;
    candidate.supported(pack).then_some(candidate)
}

/// No fallback here. A diagnostic must distinguish a valid model response from local facts.
pub async fn request_verified<T: Verified>(request: reqwest::RequestBuilder, pack: &T) -> anyhow::Result<T> {
    let response = request.send().await?.error_for_status()?.json::<serde_json::Value>().await?;
    validated(&response, pack).ok_or_else(|| anyhow::anyhow!("Incomplete or unsupported explanation"))
}

pub async fn explain<T: Verified>(client: &reqwest::Client, pack: T) -> T {
    let Ok(key) = std::env::var("EXPLANATION_API_KEY") else { return pack };
    if key.trim().is_empty() {
        return pack;
    }
    let Ok(body) = chat_body("gpt-4.1-mini", &pack) else { return pack };
    let request =
        client.post("https://api.openai.com/v1/chat/completions").bearer_auth(key).json(&body).timeout(std::time::Duration::from_secs(4));
    request_verified(request, &pack).await.unwrap_or(pack)
}

#[test]
fn rejects_incomplete_or_modified_model_output() {
    let pack = OpportunityExplanation {
        reasons: vec!["within limits".into()],
        risks: vec!["variable rate".into()],
        costs: vec!["network fees".into()],
    };
    let mut v = serde_json::json!({"choices":[{"finish_reason":"stop","message":{"content":serde_json::to_string(&pack).unwrap()}}]});
    assert_eq!(validated(&v, &pack).as_ref(), Some(&pack));
    v["choices"][0]["finish_reason"] = "length".into();
    assert!(validated(&v, &pack).is_none());
    v["choices"][0]["finish_reason"] = "stop".into();
    v["choices"][0]["message"]["refusal"] = "refused".into();
    assert!(validated(&v, &pack).is_none());
    v["choices"][0]["message"]["refusal"] = serde_json::Value::Null;
    let mut changed = pack.clone();
    changed.risks.clear();
    v["choices"][0]["message"]["content"] = serde_json::to_string(&changed).unwrap().into();
    assert!(validated(&v, &pack).is_none());
}

#[test]
fn rejects_unverified_claims() {
    let p = PortfolioExplanation { valuation: vec!["USD 10".into()], limitations: vec![] };
    for s in ["USD 100", "0x1234", "OtherContract"] {
        let mut bad = p.clone();
        bad.valuation[0] = s.into();
        assert!(!bad.supported(&p));
    }
}
