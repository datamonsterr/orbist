use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::Child,
    time::{Duration, Instant},
};

pub(super) struct Chrome {
    pub site: String,
    input: Box<dyn Write + Send>,
    output: BufReader<Box<dyn Read + Send>>,
    child: Option<Child>,
    _profile: Option<tempfile::TempDir>,
    session: String,
    id: u64,
}

impl Drop for Chrome {
    fn drop(&mut self) {
        orbist_trace::skip!("Close the private profile without recording process details");
        if let Some(child) = self.child.as_mut() {
            child.kill().ok();
            child.wait().ok();
        }
    }
}

impl Chrome {
    #[cfg(unix)]
    pub fn launch(site: &str) -> Result<Self> {
        use std::{
            os::unix::{io::OwnedFd, net::UnixStream},
            process::{Command, Stdio},
        };
        orbist_trace::skip!("The caller reports browser availability without local paths");
        let profile = tempfile::tempdir()?;
        let (client, server) = UnixStream::pair()?;
        client.set_read_timeout(Some(Duration::from_secs(3)))?;
        client.set_write_timeout(Some(Duration::from_secs(3)))?;
        let input = client.try_clone()?;
        // Chromium expects CDP on descriptors 3 and 4. Keep stdout and stderr private.
        let child=Command::new("sh").args(["-c",r#"
            exec 3<&0 4>&1 </dev/null >/dev/null
            for bin in "${CHROMIUM:-chromium}" chromium-browser google-chrome "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"; do
                if command -v "$bin" >/dev/null; then
                    exec "$bin" --remote-debugging-pipe --headless --no-first-run --disable-background-networking --disable-extensions --user-data-dir="$1" about:blank
                fi
            done
            exit 127"#,"orbist"]).arg(profile.path())
            .stdin(Stdio::from(OwnedFd::from(server.try_clone()?)))
            .stdout(Stdio::from(OwnedFd::from(server))).stderr(Stdio::null()).spawn()?;
        let mut chrome = Self {
            site: site.into(),
            input: Box::new(input),
            output: BufReader::new(Box::new(client)),
            child: Some(child),
            _profile: Some(profile),
            session: String::new(),
            id: 0,
        };
        let target = chrome.call("Target.createTarget", json!({"url":"about:blank"}))?;
        let attached = chrome.call(
            "Target.attachToTarget",
            json!({"targetId":target["targetId"],"flatten":true}),
        )?;
        chrome.session = attached["sessionId"]
            .as_str()
            .context("CDP session")?
            .into();
        chrome.call(
            "Fetch.enable",
            json!({"patterns":[{"resourceType":"Document"}]}),
        )?;
        Ok(chrome)
    }

    #[cfg(not(unix))]
    pub fn launch(_: &str) -> Result<Self> {
        orbist_trace::skip!("Descriptor passing is unavailable on this platform");
        anyhow::bail!("Chromium pipe unavailable")
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        orbist_trace::skip!("CDP commands may contain credentials");
        self.id += 1;
        let mut message = json!({"id":self.id,"method":method,"params":params});
        if !self.session.is_empty() {
            message["sessionId"] = json!(self.session);
        }
        serde_json::to_writer(&mut self.input, &message)?;
        self.input.write_all(&[0])?;
        self.input.flush()?;
        Ok(self.id)
    }

    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        orbist_trace::skip!("Never record private page content or CDP errors");
        let id = self.send(method, params)?;
        let start = Instant::now();
        loop {
            ensure!(start.elapsed() < Duration::from_secs(5), "CDP timeout");
            let mut bytes = Vec::new();
            self.output
                .by_ref()
                .take(4_194_304)
                .read_until(0, &mut bytes)?;
            ensure!(bytes.pop() == Some(0), "CDP disconnected");
            let reply: Value = serde_json::from_slice(&bytes)?;
            if reply["id"] == id {
                ensure!(reply.get("error").is_none(), "CDP failed");
                return Ok(reply["result"].clone());
            }
            if reply["method"] == "Fetch.requestPaused" {
                let p = &reply["params"];
                let request = &p["requestId"];
                if p["request"]["url"]
                    .as_str()
                    .and_then(super::origin)
                    .as_deref()
                    == Some(&self.site)
                {
                    self.send("Fetch.continueRequest", json!({"requestId":request}))?;
                } else {
                    self.send(
                        "Fetch.failRequest",
                        json!({"requestId":request,"errorReason":"BlockedByClient"}),
                    )?;
                }
            }
        }
    }

    pub fn snapshot(
        &mut self,
        click: Option<usize>,
    ) -> Result<orbist_protocol::local::BrowserFrame> {
        orbist_trace::skip!("The DOM snapshot is ephemeral and private");
        let tree = self.call("Page.getFrameTree", json!({}))?;
        let frame = &tree["frameTree"]["frame"];
        let address = frame["url"].as_str().context("page")?;
        ensure!(
            super::origin(address).as_deref() == Some(&self.site),
            "wrong origin"
        );
        let world = self.call(
            "Page.createIsolatedWorld",
            json!({"frameId":frame["id"],"worldName":"orbist"}),
        )?;
        let expression = format!(
            r#"(()=>{{
          if(location.origin!=={})return null;
          const nodes=Array.from(document.querySelectorAll('a,button,input,textarea,[contenteditable=true]')).filter(n=>n.getClientRects().length).slice(0,100);
          const node=nodes[{}];
          if(node){{node.focus();node.click()}}
          return {{address:location.href,text:(document.body?.innerText||'').slice(0,12000),
            controls:nodes.map(n=>(n.innerText||n.getAttribute('aria-label')||n.placeholder||n.name||n.type||n.tagName).slice(0,100)),
            password:document.activeElement?.type==='password',held:false,grants:[]}}
        }})()"#,
            json!(self.site),
            json!(click)
        );
        let result=self.call("Runtime.evaluate",json!({"expression":expression,"contextId":world["executionContextId"],"returnByValue":true}))?;
        Ok(serde_json::from_value(result["result"]["value"].clone())?)
    }

    #[cfg(all(unix, any(test, feature = "testing")))]
    pub fn fake(
        site: &str,
        input: impl Write + Send + 'static,
        output: impl Read + Send + 'static,
    ) -> Self {
        orbist_trace::skip!("Test sessions use an injected byte stream");
        Self {
            site: site.into(),
            input: Box::new(input),
            output: BufReader::new(Box::new(output)),
            child: None,
            _profile: None,
            session: "test".into(),
            id: 0,
        }
    }
}
