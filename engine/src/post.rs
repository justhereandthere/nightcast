//! A forecast as a message, for those who would rather be told than look.

use std::time::Duration;

use anyhow::{Context, ensure};
use serde_json::{Value, json};

use crate::forecast::Forecast;
use crate::tell::{self, Words};
use crate::verdict::Cause;

/// The forecast in a few lines.
pub fn message(forecast: &Forecast) -> String {
    let Words { headline, sure, why, then, last, remedies, checked, missed, .. } = tell::words(forecast);
    let mut said = vec![format!("{}: {:.0}%. {headline}", forecast.about.name, forecast.odds.chance() * 100.0), sure];
    said.extend(why);
    said.extend(then);
    // The kernel's are long, and why it kills is said already.
    said.extend(last.filter(|_| !matches!(forecast.causes.first(), Some((Cause::Memory { .. }, _)))));
    let mut helps: Vec<_> = forecast.remedies.iter().zip(remedies).collect();
    helps.sort_by(|(a, _), (b, _)| a.chance.total_cmp(&b.chance));
    if !helps.is_empty() {
        let each =
            helps.iter().map(|(remedy, what)| format!("{what}: {:.0}%", remedy.chance * 100.0)).collect::<Vec<_>>();
        said.push(format!("With what may help: {}.", each.join("; ")));
    }
    if forecast.rehearsal.as_ref().is_some_and(|rehearsal| !rehearsal.good) {
        said.extend(checked);
    }
    said.extend(missed);
    said.push(format!("nightcast show {}", forecast.id));
    said.join("\n")
}

/// That there is none, and why.
pub fn none(machine: &str, why: &anyhow::Error) -> String {
    format!("{machine}: there is no forecast for tonight. {}.", tell::capital(&format!("{why:#}")))
}

/// What an address takes: Discord calls the words of a message otherwise than Slack and most others.
fn body(url: &str, words: &str) -> Value {
    if host(url).is_some_and(|host| host == "discord.com" || host.ends_with(".discord.com") || host == "discordapp.com")
    {
        json!({ "content": words })
    } else {
        json!({ "text": words })
    }
}

/// The address without what is secret of it.
pub fn host(url: &str) -> Option<&str> {
    let after = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let host = after.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    (!host.is_empty()).then_some(host)
}

pub async fn post(url: &str, words: &str) -> anyhow::Result<()> {
    let host = host(url)
        .context("a message can only be posted to an address that begins with https:// or http://")?
        .to_owned();
    let (url, body) = (url.to_owned(), body(url, words).to_string());
    let answer = tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into();
        agent.post(&url).content_type("application/json").send(&body).map(|answer| answer.status())
    });
    // Neither the address nor an error that might hold it is said: whoever knows it can post there.
    let status = answer.await?.ok().with_context(|| format!("{host} could not be told"))?;
    ensure!(status.is_success(), "{host} did not take the message: it answered {status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_told_in_its_own_way_and_no_secret_is_said() {
        assert_eq!(body("https://discord.com/api/webhooks/1/s3cret", "rain"), json!({ "content": "rain" }));
        assert_eq!(body("https://hooks.slack.com/services/T/B/s3cret", "rain"), json!({ "text": "rain" }));
        assert_eq!(body("https://discord.com.example.org/hook", "rain"), json!({ "text": "rain" }));
        assert_eq!(host("https://me:s3cret@example.org:8443/hook?key=s3cret"), Some("example.org:8443"));
        assert_eq!([host("example.org"), host("https:///hook")], [None, None]);
    }
}
