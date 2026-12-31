//! Read-only response from machine egress-events. Never persist the payload.
use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq, Eq)]
pub struct Event {
    pub timestamp: String,
    pub operation: String,
    pub dest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    Timeout,
    Process,
    Exit(i32),
    Truncated,
    Invalid,
}

#[cfg(any(windows, test))]
pub(crate) fn parse(code: i32, truncated: bool, bytes: &[u8]) -> Result<Vec<Event>, ReadError> {
    if code != 0 {
        return Err(ReadError::Exit(code));
    }
    if truncated {
        return Err(ReadError::Truncated);
    }
    // Struct deserialization alone would accept positional arrays without field names.
    let objects: Vec<serde_json::Map<String, serde_json::Value>> =
        serde_json::from_slice(bytes).map_err(|_| ReadError::Invalid)?;
    let mut events = objects
        .into_iter()
        .map(|row| {
            serde_json::from_value::<Event>(serde_json::Value::Object(row))
                .map_err(|_| ReadError::Invalid)
        })
        .collect::<Result<Vec<_>, _>>()?;
    events.reverse();
    events.truncate(50);
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_output_and_invalid_responses_are_distinct() {
        let real = include_bytes!("../../../contracts/smolvm/1.46.5/egress-denied.json");
        let empty = include_bytes!("../../../contracts/smolvm/1.46.5/egress-empty.json");
        let list = parse(0, false, real).unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[0].dest, "files.pythonhosted.org");
        assert_eq!(list[3].dest, "pypi.org");
        assert!(parse(0, false, empty).unwrap().is_empty());
        assert_eq!(parse(0, true, empty), Err(ReadError::Truncated));
        assert_eq!(
            parse(0, false, &real[..real.len() / 2]),
            Err(ReadError::Invalid)
        );
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../contracts/smolvm/1.46.5/egress-cases.json"
        ))
        .unwrap();
        let bytes = |v: &serde_json::Value| serde_json::to_vec(v).unwrap();
        for key in ["notArray", "missingField"] {
            assert_eq!(
                parse(0, false, &bytes(&cases[key])),
                Err(ReadError::Invalid)
            );
        }
        assert_eq!(
            parse(0, false, br#"[["","resolve","example.org"]]"#),
            Err(ReadError::Invalid)
        );
        let failed = &cases["nonzero"];
        assert_eq!(
            parse(
                failed["exitCode"].as_i64().unwrap() as i32,
                false,
                &bytes(&failed["stdout"])
            ),
            Err(ReadError::Exit(1))
        );
        let mixed = parse(0, false, &bytes(&cases["mixed"])).unwrap();
        assert_eq!(
            mixed
                .iter()
                .map(|e| e.operation.as_str())
                .collect::<Vec<_>>(),
            ["connect", "other", "sendto", "resolve"]
        );
        assert!(mixed[2].timestamp.is_empty());
        let many = (0..55)
            .map(|i| serde_json::json!({"dest":i.to_string(),"operation":"resolve","timestamp":""}))
            .collect::<Vec<_>>();
        let bounded = parse(0, false, &serde_json::to_vec(&many).unwrap()).unwrap();
        assert_eq!(bounded.len(), 50);
        assert_eq!((&*bounded[0].dest, &*bounded[49].dest), ("54", "5"));
    }
}
