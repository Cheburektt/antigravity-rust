use crate::host_bridge::generate_hex_token;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

#[derive(Clone, Debug)]
pub struct McpViewEntry {
    pub bridge_html: String,
    pub app_html: String,
    #[allow(dead_code)]
    pub app_origin: String,
    #[allow(dead_code)]
    pub partition: String,
}

#[derive(Clone, Default)]
pub struct ProtocolRegistry {
    /// `plugin://<authority>/...` -> sidecar origin (`http://127.0.0.1:<port>`)
    pub extension_authorities: Arc<RwLock<HashMap<String, String>>>,
    /// Per-authority cookie jar for sidecar gateways (`authority` -> (`cookie_name` -> `cookie_value`))
    pub extension_cookies: Arc<RwLock<HashMap<String, HashMap<String, String>>>>,
    /// `agy-mcp-app://h-<id>/` and `agy-mcp-app://a-<id>/`
    pub mcp_views: Arc<RwLock<HashMap<String, McpViewEntry>>>,
    /// `agy-favicon://<token>/` -> (mime, bytes)
    pub favicons: Arc<RwLock<HashMap<String, (String, Vec<u8>)>>>,
}

impl ProtocolRegistry {
    pub fn set_extension_authorities(&self, map: HashMap<String, String>) {
        if let Ok(mut g) = self.extension_authorities.write() {
            for (k, v) in map {
                g.insert(k, v);
            }
        }
    }

    pub fn lookup_extension_origin(&self, authority: &str) -> Option<String> {
        self.extension_authorities
            .read()
            .ok()
            .and_then(|g| g.get(authority).cloned())
    }

    pub fn store_extension_cookies(&self, authority: &str, set_cookies: &[String]) {
        if set_cookies.is_empty() {
            return;
        }
        if let Ok(mut g) = self.extension_cookies.write() {
            let jar = g.entry(authority.to_string()).or_default();
            for raw in set_cookies {
                let first_part = raw.split(';').next().unwrap_or("").trim();
                if let Some((k, v)) = first_part.split_once('=') {
                    let key = k.trim();
                    let val = v.trim();
                    if !key.is_empty() {
                        if val.is_empty() {
                            jar.remove(key);
                        } else {
                            jar.insert(key.to_string(), val.to_string());
                        }
                    }
                }
            }
        }
    }

    pub fn get_extension_cookie_header(&self, authority: &str) -> Option<String> {
        let g = self.extension_cookies.read().ok()?;
        let jar = g.get(authority)?;
        if jar.is_empty() {
            return None;
        }
        let joined = jar
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        Some(joined)
    }

    pub fn create_mcp_view(
        &self,
        html: String,
        server_name: Option<String>,
    ) -> serde_json::Value {
        let id = generate_hex_token(12);
        let bridge_host = format!("h-{id}");
        let app_host = format!("a-{id}");
        let bridge_origin = format!("agy-mcp-app://{bridge_host}");
        let app_origin = format!("agy-mcp-app://{app_host}");
        let partition_suffix = server_name
            .unwrap_or_else(|| "default".to_string())
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect::<String>();
        let partition = format!("persist:mcp-app-{partition_suffix}");

        let bridge_html = format!(
            r#"<!DOCTYPE html>
<html>
<head><meta charset="utf-8"><style>html,body,iframe{{margin:0;padding:0;width:100%;height:100%;border:0;overflow:hidden;background:transparent;}}</style></head>
<body>
<iframe id="mcp-app-frame" src="{app_origin}/" allow="clipboard-read; clipboard-write"></iframe>
<script>
(function() {{
  const frame = document.getElementById('mcp-app-frame');
  const appOrigin = {app_origin_json};
  window.addEventListener('message', function(ev) {{
    if (ev.source === frame.contentWindow && ev.origin === appOrigin) {{
      if (window.parent && window.parent !== window) {{
        window.parent.postMessage({{ __agyMcpBridge: true, direction: 'from-app', payload: ev.data }}, '*');
      }}
    }} else if (ev.data && ev.data.__agyMcpBridge && ev.data.direction === 'to-app') {{
      frame.contentWindow && frame.contentWindow.postMessage(ev.data.payload, appOrigin);
    }}
  }});
}})();
</script>
</body>
</html>"#,
            app_origin = app_origin,
            app_origin_json = serde_json::to_string(&app_origin).unwrap_or_else(|_| "\"\"".to_string())
        );

        let entry = McpViewEntry {
            bridge_html,
            app_html: html,
            app_origin: app_origin.clone(),
            partition: partition.clone(),
        };

        if let Ok(mut g) = self.mcp_views.write() {
            g.insert(id.clone(), entry);
        }

        serde_json::json!({
            "src": format!("{bridge_origin}/"),
            "partition": partition,
            "appOrigin": app_origin,
            "bridgeOrigin": bridge_origin,
        })
    }

    pub fn lookup_mcp_html(&self, host: &str) -> Option<String> {
        let g = self.mcp_views.read().ok()?;
        if let Some(id) = host.strip_prefix("h-") {
            g.get(id).map(|e| e.bridge_html.clone())
        } else if let Some(id) = host.strip_prefix("a-") {
            g.get(id).map(|e| e.app_html.clone())
        } else {
            None
        }
    }

    pub fn lookup_favicon(&self, token: &str) -> Option<(String, Vec<u8>)> {
        self.favicons.read().ok()?.get(token).cloned()
    }
}
