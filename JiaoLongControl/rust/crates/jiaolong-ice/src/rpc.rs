//! 进程内 daemon 桥：直接调用 `jiaolongd::rpc_json`，无 TCP / 无额外进程。

use serde_json::{json, Value};

pub fn boot(version: &str, port: u16) -> jiaolongd::State {
    jiaolongd::start_in_process(Some(version), Some(port))
}

/// 调用 RPC，返回 `(Message, Data)`；失败返回 `Err(Message)`。
pub fn call_msg(
    state: &jiaolongd::State,
    method: &str,
    params: Value,
) -> Result<(String, Value), String> {
    let raw = jiaolongd::rpc_json(state, method, &params);
    let v: Value = serde_json::from_str(&raw).map_err(|e| format!("响应解析失败: {e}"))?;
    if v.get("Success").and_then(Value::as_bool).unwrap_or(false) {
        Ok((
            v.get("Message").and_then(Value::as_str).unwrap_or("成功").to_string(),
            v.get("Data").cloned().unwrap_or(Value::Null),
        ))
    } else {
        let msg = v
            .get("Message")
            .and_then(Value::as_str)
            .unwrap_or("调用失败")
            .to_string();
        Err(msg)
    }
}

/// 调用 RPC 并取出 `Data`。
pub fn call(state: &jiaolongd::State, method: &str, params: Value) -> Result<Value, String> {
    call_msg(state, method, params).map(|(_, d)| d)
}

pub fn call_no_params(state: &jiaolongd::State, method: &str) -> Result<Value, String> {
    call(state, method, json!({}))
}

pub fn shutdown(state: &jiaolongd::State) {
    jiaolongd::shutdown_cleanup(state);
}
