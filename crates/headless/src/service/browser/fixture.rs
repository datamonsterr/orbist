#![allow(clippy::unwrap_used)]
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
};

pub(super) const SITE: &str = "https://example.test";

pub(super) fn endpoint(mut stream: UnixStream) -> Vec<String> {
    orbist_trace::skip!("Fake CDP transport for local service and GPUI tests");
    let mut typed = vec![];
    let mut password = false;
    for command in BufReader::new(stream.try_clone().unwrap()).split(0) {
        let message: serde_json::Value = serde_json::from_slice(&command.unwrap()).unwrap();
        let result = match message["method"].as_str().unwrap() {
            "Page.navigate" => json!({}),
            "Page.getFrameTree" => json!({"frameTree":{"frame":{"id":"f","url":SITE}}}),
            "Page.createIsolatedWorld" => json!({"executionContextId":1}),
            "Runtime.evaluate" => {
                let expression = message["params"]["expression"].as_str().unwrap();
                if expression.contains("nodes[1]") {
                    password = true;
                }
                if expression.contains("nodes[0]") {
                    password = false;
                }
                json!({"result":{"value":{"text":"Mail","address":SITE,"controls":["Name","Password"],"held":false,"password":password,"grants":[]}}})
            }
            "Input.insertText" => {
                typed.push(message["params"]["text"].as_str().unwrap().to_owned());
                json!({})
            }
            _ => unreachable!(),
        };
        serde_json::to_writer(&mut stream, &json!({"id":message["id"],"result":result})).unwrap();
        stream.write_all(&[0]).unwrap();
    }
    typed
}

impl crate::testing::Embedded {
    pub fn browser_endpoint(
        &self,
        task: String,
    ) -> std::io::Result<std::thread::JoinHandle<Vec<String>>> {
        orbist_trace::skip!("Attach the fake CDP socket only to an embedded test service");
        let (client, server) = UnixStream::pair()?;
        let input = client.try_clone()?;
        self.run_with_service(move |_, service| {
            service
                .browsers
                .0
                .insert(task, super::Chrome::fake(SITE, input, client));
        })
        .ok_or_else(|| std::io::Error::other("service stopped"))?;
        std::thread::Builder::new().spawn(move || endpoint(server))
    }
}
