//! The existing online-list API encodes Discord IDs as JSON numbers. Keep
//! those values out of JS Number, including when checking the server receipt.
use ultros_api_types::list::{AdoptGuestListResponse, MakeListOnline};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn online_payload(
    owner: &str,
    id: &str,
    revision: &str,
    scope: &str,
    snapshot: &[u8],
) -> Result<String, String> {
    if snapshot.is_empty() || snapshot.len() > 512 * 1024 {
        return Err("Invalid document size".into());
    }
    serde_json::to_string(&MakeListOnline {
        expected_owner: owner.parse().map_err(|_| "Invalid account")?,
        device_list_id: id.to_string(),
        source_revision: revision.to_string(),
        wdr_filter: serde_json::from_str(scope).map_err(|_| "Choose a market")?,
        snapshot: snapshot.to_vec(),
    })
    .map_err(|_| "Cannot encode list".into())
}

#[wasm_bindgen]
pub fn online_receipt(body: &str, owner: &str, id: &str, revision: &str) -> Result<i32, String> {
    let receipt: AdoptGuestListResponse =
        serde_json::from_str(body).map_err(|_| "Invalid receipt")?;
    if receipt.list_id <= 0
        || receipt.owner.to_string() != owner
        || receipt.device_list_id != id
        || receipt.source_revision != revision
    {
        return Err("The receipt did not match this list".into());
    }
    Ok(receipt.list_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receipt_must_match_the_exact_discord_id_and_uploaded_revision() {
        let owner = "812741005137670005";
        let body = online_payload(owner, "device:local", "17", r#"{"World":63}"#, &[5, 8]).unwrap();
        let msg: MakeListOnline = serde_json::from_str(&body).unwrap();
        assert_eq!(msg.expected_owner.to_string(), owner);
        assert_eq!(msg.snapshot, [5, 8]);
        let reply = r#"{"owner":812741005137670005,"list_id":42,"device_list_id":"device:local","source_revision":"17"}"#;
        assert_eq!(online_receipt(reply, owner, "device:local", "17"), Ok(42));
        assert!(online_receipt(reply, "812741005137670004", "device:local", "17").is_err());
        assert!(online_receipt(reply, owner, "device:other", "17").is_err());
        assert!(online_receipt(reply, owner, "device:local", "18").is_err());
        assert!(
            online_payload(
                owner,
                "device:local",
                "17",
                r#"{"World":63}"#,
                &vec![0; 512 * 1024 + 1]
            )
            .is_err()
        );
    }
}
