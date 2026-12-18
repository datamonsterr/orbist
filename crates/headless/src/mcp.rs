use std::{io, path::PathBuf, sync::Arc};

use orbist_protocol::{LocalReply, LocalRequest};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt,
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::RequestContext,
};
use serde_json::{Map, Value, json};

use crate::{
    local,
    tools::{DECLARED, Declared},
};

struct Actions {
    state: PathBuf,
    agent: String,
}

fn failed(error: impl Into<Box<dyn std::error::Error>>) -> ErrorData {
    ErrorData::internal_error(error.into().to_string(), None)
}

impl Actions {
    async fn ask(&self, request: LocalRequest) -> Result<LocalReply, ErrorData> {
        local::call(&self.state, &request).await.map_err(failed)
    }
}

fn schema(declared: &Declared) -> Map<String, Value> {
    orbist_trace::skip!("Static MCP argument schema");
    let properties: Map<String, Value> = declared
        .required
        .iter()
        .chain(declared.optional)
        .map(|field| {
            (
                (*field).to_owned(),
                if *field=="action" { json!({"type":"string","enum":["create","home","board","settings","progress","usage"]}) } else if matches!(*field, "offset" | "limit") {
                    json!({"type":"integer","minimum":0})
                } else {
                    json!({ "type": "string" })
                },
            )
        })
        .collect();
    Map::from_iter([
        ("type".to_owned(), json!("object")),
        ("properties".to_owned(), Value::Object(properties)),
        ("required".to_owned(), json!(declared.required)),
    ])
}

impl ServerHandler for Actions {
    fn get_info(&self) -> ServerConfig {
        orbist_trace::skip!("Static built-in skill is part of MCP initialization");
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(orbist_engine::work::ORBIST_CONFIG)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let agent = self.agent.clone();
        match self.ask(LocalRequest::Tools { agent }).await? {
            LocalReply::Tools(offered) => Ok(ListToolsResult::with_all_items(
                DECLARED
                    .iter()
                    .filter(|declared| offered.iter().any(|name| name == declared.name))
                    .map(|declared| {
                        Tool::new(
                            declared.name,
                            declared.description,
                            Arc::new(schema(declared)),
                        )
                    })
                    .collect(),
            )),
            LocalReply::Refused { reason } => Err(failed(reason)),
            _ => Err(failed("unexpected reply")),
        }
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let call = LocalRequest::Tool {
            agent: self.agent.clone(),
            name: request.name.into_owned(),
            arguments: Value::Object(request.arguments.unwrap_or_default()),
        };
        let result = match self.ask(call).await? {
            LocalReply::Output(output) => {
                CallToolResult::success(vec![ContentBlock::text(output.to_string())])
            }
            LocalReply::Refused { reason } => {
                CallToolResult::error(vec![ContentBlock::text(reason)])
            }
            _ => return Err(failed("unexpected reply")),
        };
        Ok(result.into())
    }
}

pub(crate) async fn serve(state: PathBuf, agent: String) -> io::Result<()> {
    let running = Actions { state, agent }
        .serve(rmcp::transport::stdio())
        .await
        .map_err(io::Error::other)?;
    running.waiting().await.map_err(io::Error::other)?;
    Ok(())
}
