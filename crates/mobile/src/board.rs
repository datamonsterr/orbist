use super::{BTreeMap, Context, Deserialize, Inner, Result, Serialize, Value, ensure, json, token};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Serialize, Deserialize, Default)]
pub(super) struct Board {
    pub history: Vec<Value>,
    cards: Vec<Value>,
    threads: BTreeMap<String, Vec<Value>>,
    turn: Value,
    submissions: BTreeMap<String, Value>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

impl Board {
    fn ask(&mut self, text: &str, at: u64) {
        let mut previous = self.turn.take();
        if let Some(obj) = previous.as_object_mut() {
            obj.remove("previous");
        }
        self.turn = json!({"you":text,"sentAt":at,"previous":previous,"reply":null});
    }

    pub(super) fn offline_ask(&mut self, device: &str, text: &str) -> Value {
        let at = now();
        self.ask(text.trim(), at);
        let event = json!({"from":device,"channel":"inf:converse","args":[{"text":text}],"at":at});
        self.history.push(event.clone());
        event
    }

    fn thread(&self, id: &str) -> Value {
        json!({"cardId":id,"messages":self.threads.get(id).map_or(&[][..],Vec::as_slice)})
    }
    fn conversation(&self, query: &Value) -> Value {
        let limit =
            usize::try_from(query["limit"].as_u64().unwrap_or(30).clamp(1, 100)).unwrap_or(100);
        let before = query["before"]["id"]
            .as_str()
            .and_then(|s| s.parse().ok())
            .unwrap_or(self.history.len());
        let mut reply = Value::Null;
        let mut rounds = Vec::new();
        for (i, event) in self.history.iter().enumerate().rev() {
            if event["command"] == "reply" && reply.is_null() {
                reply = json!({"text":event["text"]});
            } else if event["channel"] == "inf:converse" {
                let first = &event["args"][0];
                let you = first
                    .as_str()
                    .or_else(|| first["text"].as_str())
                    .unwrap_or_default()
                    .trim();
                if i < before {
                    if rounds.len() == limit {
                        return json!({"rounds":rounds,"more":true});
                    }
                    rounds.push(json!({"id":format!("{i:020}"),"kind":"message","you":you,"reply":reply,"at":event["at"]}));
                }
                reply = Value::Null;
            }
        }
        json!({"rounds":rounds,"more":false})
    }
    fn read(&self, ch: &str, id: &str, host: &str) -> Option<Value> {
        Some(match ch {
            "inf:cards:list" => json!(self.cards),
            "inf:cards:thread" => self.thread(id),
            "inf:conversation:last-turn" => self.turn.clone(),
            "inf:conversation:state" => json!({"busy":false}),
            "inf:computers:presence" => json!([{"id":host,"name":"Orbist","inReach":true}]),
            "inf:app:first-run" => json!({"done":true,"gateOpen":false,"firstTurnAt":1}),
            "inf:tasks:board" => json!({"seq":0,"tasks":[],"projects":[],"links":[]}),
            "inf:feed:recent" => json!(
                self.history
                    .iter()
                    .rev()
                    .filter_map(|v| v.get("feed"))
                    .take(50)
                    .collect::<Vec<_>>()
            ),
            "inf:cards:seen" | "inf:cards:seen-update" => json!({}),
            _ => return None,
        })
    }
}

impl Inner {
    pub(super) fn operator(&mut self, cmd: &str, text: &str) -> Result<Value> {
        ensure!(
            !text.trim().is_empty() && text.len() <= 8192,
            "expected text (1–8192 bytes)"
        );
        let mut next = self.data.clone();
        let b = &mut next.board;
        let at = now();
        let mut event = json!({"command":cmd,"text":text,"at":at,"feed":{"kind":"firstmate_note","text":text,"at":at}});
        match cmd {
            "reply" => {
                if b.turn.is_null() {
                    b.turn = json!({"you":"","sentAt":at});
                }
                b.turn["reply"] = json!({"text":text});
            }
            "question" | "note" => {
                ensure!(b.cards.len() < 100, "close a card first");
                let id = token()?;
                event["cardId"] = json!(id);
                let body = text
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                let mut card = json!({"id":id,"author":"firstmate","createdAt":at,"title":if cmd=="note"{"Note"}else{"Question"},"body":format!("<p>{body}</p>"),"actions":[]});
                if cmd == "question" {
                    card["actions"] =
                        json!([{"id":"yes","label":"Yes","default":true},{"id":"no","label":"No"}]);
                } else {
                    card["noteDone"] = json!({"label":"Done"});
                }
                b.cards.insert(0, card);
            }
            _ => anyhow::bail!("unknown command"),
        }
        b.history.push(event.clone());
        self.commit(next)?;
        if cmd == "reply" {
            self.push("inf:event", &json!({"type":"firstmate_reply"}));
        } else {
            self.push("inf:cards", &json!(self.data.board.cards));
        }
        Ok(event)
    }

    pub(super) fn invoke(
        &mut self,
        device: &str,
        host: &str,
        ch: &str,
        args: &[Value],
    ) -> Result<Value> {
        orbist_trace::skip!("Companion dispatch includes private phone text");
        let first = args.first().unwrap_or(&Value::Null);
        let id = first.as_str().unwrap_or_default();
        if ch == "inf:conversation:thread" {
            return Ok(self.data.board.conversation(first));
        }
        if let Some(read) = self.data.board.read(ch, id, host) {
            return Ok(read);
        }
        let at = now();
        let mut next = self.data.clone();
        let b = &mut next.board;
        let event = json!({"from":device,"channel":ch,"args":args,"at":at});
        let mut answer = json!({});
        let (channel, payload) = if ch == "inf:converse" {
            let text = first
                .as_str()
                .or_else(|| first["text"].as_str())
                .unwrap_or_default();
            ensure!(
                !text.trim().is_empty()
                    && crate::fits_composer(text)
                    && first["replaces"].is_null()
                    && first["images"].as_array().is_none_or(Vec::is_empty),
                "invalid message"
            );
            b.ask(text.trim(), at);
            answer = json!({"ok":true});
            ("inf:event", json!({"type":"user_turn"}))
        } else {
            let index = match ch {
                "inf:cards:act" => 4,
                "inf:cards:note-done" | "inf:cards:close" => 1,
                "inf:cards:reply" => 2,
                "inf:cards:minimize" => usize::MAX,
                _ => anyhow::bail!("unsupported"),
            };
            if let Some(sub) = args.get(index).and_then(|v| v["id"].as_str()) {
                ensure!(sub.len() <= 128 && !sub.is_empty(), "invalid submission");
                let key = format!("{device}:{sub}");
                let request = json!([ch, args]);
                if let Some(old) = b.submissions.insert(key, request.clone()) {
                    ensure!(old == request, "changed submission");
                    return Ok(answer);
                }
            }
            let pos = b
                .cards
                .iter()
                .position(|c| c["id"] == id)
                .context("closed card")?;
            let second = args.get(1).unwrap_or(&Value::Null);
            if ch == "inf:cards:reply" {
                let text = second["text"].as_str().unwrap_or_default();
                let notes = second["notes"].as_array().map_or(&[][..], Vec::as_slice);
                ensure!(
                    (!text.trim().is_empty() || !notes.is_empty())
                        && notes.len() <= 64
                        && notes
                            .iter()
                            .all(|n| n["comment"].is_string() && n["start"].is_u64()),
                    "invalid reply"
                );
                b.threads.entry(id.into()).or_default().push(json!({"who":"captain","text":text,"at":at,"notes":notes,"answers":second["answers"]}));
                ("inf:cards:thread", b.thread(id))
            } else {
                if ch == "inf:cards:minimize" {
                    b.cards[pos]["minimized"] = json!(second.as_bool().context("expected flag")?);
                } else {
                    if ch == "inf:cards:act" {
                        ensure!(
                            b.cards[pos]["actions"].as_array().is_some_and(|actions| {
                                actions.iter().any(|a| a["id"] == *second)
                            }),
                            "invalid choice"
                        );
                    }
                    if ch == "inf:cards:note-done" {
                        ensure!(b.cards[pos]["noteDone"].is_object(), "not a note");
                    }
                    b.cards.remove(pos);
                }
                ("inf:cards", json!(b.cards))
            }
        };
        b.history.push(event.clone());
        self.commit(next)?;
        self.events.send(event).ok();
        self.push(channel, &payload);
        Ok(answer)
    }
}
