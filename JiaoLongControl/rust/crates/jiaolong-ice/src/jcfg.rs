//! serde_json Value 的路径读写助手（配置结构完全沿用 daemon 的 PascalCase JSON）。

use serde_json::{json, Value};

pub const NULL: Value = Value::Null;

fn as_f64(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => 0.0,
    }
}

/// 读取路径值（支持 `A.B.3.C`；索引段为数字）。缺失返回 `&NULL`。
pub fn get<'a>(v: &'a Value, path: &str) -> &'a Value {
    let mut cur = v;
    for seg in path.split('.') {
        if seg.is_empty() {
            continue;
        }
        cur = match seg.parse::<usize>() {
            Ok(i) => match cur.get(i) {
                Some(x) => x,
                None => return &NULL,
            },
            Err(_) => match cur.get(seg) {
                Some(x) => x,
                None => return &NULL,
            },
        };
    }
    cur
}

pub fn set(v: &mut Value, path: &str, val: Value) {
    let segs: Vec<&str> = path.split('.').filter(|s| !s.is_empty()).collect();
    let Some((last, parents)) = segs.split_last() else {
        return;
    };
    let mut cur = v;
    for seg in parents {
        if let Ok(i) = seg.parse::<usize>() {
            if !cur.is_array() {
                *cur = json!([]);
            }
            let arr = cur.as_array_mut().unwrap();
            while arr.len() <= i {
                arr.push(json!({}));
            }
            cur = &mut arr[i];
        } else {
            if !cur.is_object() {
                *cur = json!({});
            }
            cur = cur
                .as_object_mut()
                .unwrap()
                .entry((*seg).to_string())
                .or_insert_with(|| json!({}));
        }
    }
    if let Ok(i) = last.parse::<usize>() {
        if cur.is_array() {
            let arr = cur.as_array_mut().unwrap();
            while arr.len() <= i {
                arr.push(json!({}));
            }
            arr[i] = val;
        }
    } else {
        if !cur.is_object() {
            *cur = json!({});
        }
        if let Some(obj) = cur.as_object_mut() {
            obj.insert((*last).to_string(), val);
        }
    }
}

pub fn f(v: &Value, path: &str) -> f64 {
    as_f64(get(v, path))
}
pub fn iv(v: &Value, path: &str) -> i32 {
    as_f64(get(v, path)).round() as i32
}
pub fn b(v: &Value, path: &str) -> bool {
    match get(v, path) {
        Value::Bool(x) => *x,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}
pub fn s(v: &Value, path: &str) -> String {
    match get(v, path) {
        Value::String(x) => x.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(x) => x.to_string(),
        _ => String::new(),
    }
}
pub fn arr<'a>(v: &'a Value, path: &str) -> &'a [Value] {
    get(v, path).as_array().map(|a| a.as_slice()).unwrap_or(&[])
}
pub fn obj<'a>(v: &'a Value, path: &str) -> Option<&'a serde_json::Map<String, Value>> {
    get(v, path).as_object()
}
