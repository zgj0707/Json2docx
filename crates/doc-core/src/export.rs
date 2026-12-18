use crate::error::DocError;
use crate::model::Document;
use crate::validate::validate_document;

/// 校验并导出规范化 JSON 字符串。
pub fn export_json(doc: &Document, pretty: bool) -> Result<String, DocError> {
    validate_document(doc).map_err(DocError::validation)?;
    if pretty {
        Ok(serde_json::to_string_pretty(doc)?)
    } else {
        Ok(serde_json::to_string(doc)?)
    }
}
