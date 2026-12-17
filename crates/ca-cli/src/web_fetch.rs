//! The network behind the model's `web_fetch`: `ca-net`'s guarded fetcher, trusting the company's CA when one is
//! kept. The client is made when the first fetch is asked for, and kept.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use ca_tools::web::{Page, Transport};

pub struct Net {
    ca: Option<PathBuf>,
    fetcher: OnceLock<Result<ca_net::fetch::Fetcher, String>>,
}

/// The tool, reading through this program's network.
pub fn tool(ca: Option<PathBuf>) -> Arc<dyn ca_tools::Tool> {
    ca_tools::web::tool(Arc::new(Net { ca, fetcher: OnceLock::new() }))
}

/// Drops a server's tool that has the name of the native `web_fetch` (Arena's own is called just that), so the model is
/// never given two tools of one name: the native one is kept when it is offered.
pub fn one_of_a_name(tools: &mut Vec<Arc<dyn ca_tools::Tool>>) {
    tools.retain(|t| t.def().name != ca_tools::web::NAME);
}

/// What joins later, with the same kept out of it.
pub fn later_without_the_name(
    mut later: tokio::sync::mpsc::UnboundedReceiver<ca_agent::Joined>,
) -> tokio::sync::mpsc::UnboundedReceiver<ca_agent::Joined> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(mut j) = later.recv().await {
            one_of_a_name(&mut j.tools);
            one_of_a_name(&mut j.deferred);
            if tx.send(j).is_err() {
                break;
            }
        }
    });
    rx
}

#[async_trait::async_trait]
impl Transport for Net {
    async fn get(&self, url: &str, max_bytes: usize) -> Result<Page, String> {
        let fetcher = self
            .fetcher
            .get_or_init(|| ca_net::fetch::Fetcher::new(self.ca.as_deref()).map_err(|e| e.to_string()))
            .as_ref()
            .map_err(Clone::clone)?;
        let p = fetcher.get(url, max_bytes).await.map_err(|e| e.0)?;
        Ok(Page {
            url: p.url,
            status: p.status,
            content_type: p.content_type,
            body: p.body,
            cut: p.cut,
            length: p.length,
            moved_to: p.moved_to,
            hops: p.hops,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tool's caps and the network's are the same numbers.
    #[test]
    fn the_tools_caps_are_the_networks() {
        assert_eq!(ca_tools::web::DEFAULT_BYTES, ca_net::fetch::DEFAULT_BYTES);
        assert_eq!(ca_tools::web::MOST_BYTES, ca_net::fetch::MOST_BYTES);
    }

    /// The tool as a session has it refuses this machine, and says why, whatever the model is told by a page.
    #[tokio::test]
    async fn the_tool_a_session_has_refuses_an_address_on_this_machine() {
        let t = tool(None);
        let d = std::env::temp_dir();
        let ctx = ca_tools::Context::new(
            Arc::new(ca_workspace::Workspace::open(&d, &[]).expect("workspace")),
            None,
            std::time::Duration::from_secs(5),
        );
        for url in
            ["http://127.0.0.1:9/", "http://localhost/", "http://169.254.169.254/latest/meta-data/", "http://[::1]/"]
        {
            let o = t.run(serde_json::json!({"url": url}), &ctx).await;
            assert!(o.is_error && o.text.contains("refused"), "{url}: {}", o.text);
        }
    }
}
