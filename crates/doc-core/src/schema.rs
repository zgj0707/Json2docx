use crate::model::Document;
use schemars::schema_for;

/// 从 Rust AST 契约生成标准 JSON Schema。
pub fn generate_json_schema() -> serde_json::Value {
    let schema = schema_for!(Document);
    serde_json::to_value(&schema).expect("Document JSON Schema 序列化不应失败")
}
