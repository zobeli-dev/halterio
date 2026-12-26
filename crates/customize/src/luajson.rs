//! JSON in and out of a customization's VM: arguments and answers of
//! service calls, and the context a slot gives its view.

use mlua::{Lua, Table, Value};
use serde_json::{Map, Number, Value as Json};

const MAX_DEPTH: usize = 32;

/// `json` as a Lua value. Objects and arrays become tables; `frozen` makes
/// every table read-only (a slot's context).
pub fn to_lua(lua: &Lua, json: &Json, frozen: bool) -> mlua::Result<Value> {
    to_lua_at(lua, json, frozen, 0)
}

fn to_lua_at(lua: &Lua, json: &Json, frozen: bool, depth: usize) -> mlua::Result<Value> {
    if depth > MAX_DEPTH {
        return Err(mlua::Error::RuntimeError("the data is nested too deeply".into()));
    }
    Ok(match json {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Boolean(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) if i.unsigned_abs() < (1 << 53) => Value::Integer(i),
            _ => Value::Number(n.as_f64().unwrap_or(0.0)),
        },
        Json::String(s) => Value::String(lua.create_string(s)?),
        Json::Array(items) => {
            let table = lua.create_table_with_capacity(items.len(), 0)?;
            for (ix, item) in items.iter().enumerate() {
                table.raw_set(ix + 1, to_lua_at(lua, item, frozen, depth + 1)?)?;
            }
            seal(&table, frozen);
            Value::Table(table)
        }
        Json::Object(map) => {
            let table = lua.create_table_with_capacity(0, map.len())?;
            for (key, item) in map {
                table.raw_set(key.as_str(), to_lua_at(lua, item, frozen, depth + 1)?)?;
            }
            seal(&table, frozen);
            Value::Table(table)
        }
    })
}

fn seal(table: &Table, frozen: bool) {
    if frozen {
        table.set_readonly(true);
    }
}

/// A Lua value as JSON. A table with keys 1..n is an array; any other table
/// is an object with its string (or number) keys. Functions and userdata are
/// refused.
pub fn from_lua(value: &Value) -> Result<Json, String> {
    from_lua_at(value, 0)
}

fn from_lua_at(value: &Value, depth: usize) -> Result<Json, String> {
    if depth > MAX_DEPTH {
        return Err("the data is nested too deeply (or refers to itself)".into());
    }
    Ok(match value {
        Value::Nil => Json::Null,
        Value::Boolean(b) => Json::Bool(*b),
        Value::Integer(i) => Json::Number(Number::from(*i)),
        Value::Number(n) => Number::from_f64(*n).map_or(Json::Null, Json::Number),
        Value::String(s) => Json::String(s.to_string_lossy().to_string()),
        Value::Table(table) => {
            let len = table.raw_len();
            let mut count = 0usize;
            for pair in table.clone().pairs::<Value, Value>() {
                pair.map_err(|e| e.to_string())?;
                count += 1;
            }
            if len > 0 && count == len {
                let mut items = Vec::with_capacity(len);
                for ix in 1..=len {
                    let item: Value = table.raw_get(ix).map_err(|e| e.to_string())?;
                    items.push(from_lua_at(&item, depth + 1)?);
                }
                Json::Array(items)
            } else {
                let mut map = Map::new();
                for pair in table.clone().pairs::<Value, Value>() {
                    let (key, item) = pair.map_err(|e| e.to_string())?;
                    let key = match key {
                        Value::String(s) => s.to_string_lossy().to_string(),
                        Value::Integer(i) => i.to_string(),
                        Value::Number(n) => n.to_string(),
                        other => {
                            return Err(format!("a {} can't be a key in data", other.type_name()));
                        }
                    };
                    map.insert(key, from_lua_at(&item, depth + 1)?);
                }
                Json::Object(map)
            }
        }
        other => return Err(format!("a {} can't be sent as data", other.type_name())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_freezes() {
        let lua = Lua::new();
        let json = serde_json::json!({ "a": [1, 2.5, "x", true], "b": { "c": null } });
        let value = to_lua(&lua, &json, true).unwrap();
        let back = from_lua(&value).unwrap();
        assert_eq!(back, serde_json::json!({ "a": [1, 2.5, "x", true], "b": {} }));
        lua.globals().set("ctx", value).unwrap();
        assert!(lua.load("ctx.a[1] = 9").exec().is_err(), "frozen context");
        assert!(from_lua(&Value::Function(lua.create_function(|_, ()| Ok(())).unwrap())).is_err());
        let cyclic: Table = lua.load("local t = {} t.t = t return t").eval().unwrap();
        assert!(from_lua(&Value::Table(cyclic)).is_err());
    }
}
