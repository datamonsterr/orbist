// Port of stablyai/orca src/main/speech (see notices/orca-MIT.txt).
use orbist_engine::execution::Vault;
use secrecy::{ExposeSecret, SecretString};
use std::time::Duration;
use url::{Host, Url};

const ENTRY: &str = "speech";
const LOCKED: &str = "Cannot access the dictation vault.";
const INVALID: &str = "Use an HTTPS base URL or HTTP on localhost.";
const BAD_RESPONSE: &str = "No usable speech returned. Check the model and try again.";

#[derive(Debug)]
pub(super) struct Target {
    pub base: String,
    pub model: String,
    pub key: SecretString,
}

impl Target {
    pub fn load(vault: &dyn Vault) -> Result<Option<Self>, &'static str> {
        orbist_trace::skip!("The sealed provider includes credentials");
        let Some(value) = vault.load(ENTRY).map_err(|_| LOCKED)? else {
            return Ok(None);
        };
        let (base, model, key): (String, String, String) =
            serde_json::from_str(value.expose_secret()).map_err(|_| LOCKED)?;
        Ok(Some(Self {
            base,
            model,
            key: key.into(),
        }))
    }

    pub fn verify(&mut self, vault: &dyn Vault) -> Result<(), &'static str> {
        orbist_trace::event!("dictation.verify");
        self.base = self.base.trim().trim_end_matches('/').to_owned();
        self.model = self.model.trim().to_owned();
        if self.key.expose_secret().is_empty()
            && let Some(saved) = Self::load(vault)?
            && saved.base == self.base
        {
            self.key = saved.key;
        }
        self.post(None)?;
        let value = serde_json::to_string(&(&self.base, &self.model, self.key.expose_secret()))
            .map_err(|_| LOCKED)?;
        vault.store(ENTRY, &value.into()).map_err(|_| LOCKED)
    }

    pub fn post(&self, audio: Option<&[u8]>) -> Result<String, &'static str> {
        orbist_trace::event!("dictation.request", "verify": audio.is_none());
        let url = Url::parse(&self.base).map_err(|_| INVALID)?;
        let local = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain("localhost")) => true,
            _ => false,
        };
        if !(url.scheme() == "https" || (local && url.scheme() == "http"))
            || url.password().is_some()
            || !url.username().is_empty()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(INVALID);
        }
        let key = self.key.expose_secret();
        if self.model.is_empty()
            || self.model.contains(char::is_control)
            || !key.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err("Check the model and API key.");
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(if audio.is_some() {
                60
            } else {
                10
            })))
            .build()
            .into();
        let endpoint = format!(
            "{}/audio/transcriptions",
            url.as_str().trim_end_matches('/')
        );
        let mut request = agent.post(endpoint.as_str()).header(
            "Content-Type",
            "multipart/form-data; boundary=OrbistSpeechBoundary",
        );
        if !key.is_empty() {
            let mut auth = ureq::http::HeaderValue::from_str(&format!("Bearer {key}"))
                .map_err(|_| "Invalid API key.")?;
            auth.set_sensitive(true);
            request = request.header("Authorization", auth);
        }
        // Orca verifies with an empty form. Authenticated endpoints usually reject the missing file.
        let mut body = Vec::new();
        if let Some(wav) = audio {
            body.extend_from_slice(format!("--OrbistSpeechBoundary\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{}\r\n--OrbistSpeechBoundary\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dictation.wav\"\r\nContent-Type: audio/wav\r\n\r\n",self.model).as_bytes());
            body.extend_from_slice(wav);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(b"--OrbistSpeechBoundary--\r\n");
        let mut response = request.send(body.as_slice()).map_err(
            |_| "Cannot reach the transcription endpoint. Check the base URL and connection.",
        )?;
        let status = response.status().as_u16();
        orbist_trace::event!("dictation.response","status":status);
        match status {
            401 | 403 => return Err("Transcription rejected the API key."),
            404 | 405 => {
                return Err(
                    "Transcription endpoint or model not found. Check the base URL and model.",
                );
            }
            200..=299 | 400 | 422 if audio.is_none() => return Ok(String::new()),
            200..=299 => (),
            _ => return Err("Transcription failed. Check the model and provider."),
        }
        let data = response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_string()
            .map_err(|_| BAD_RESPONSE)?;
        #[derive(serde::Deserialize)]
        struct Transcript {
            text: String,
        }
        let transcript: Transcript = serde_json::from_str(&data).map_err(|_| BAD_RESPONSE)?;
        let text = transcript.text.trim();
        if text.is_empty() || (!key.is_empty() && text.contains(key)) {
            return Err(BAD_RESPONSE);
        }
        Ok(text.to_owned())
    }
}
