//! The ExperienceProtocol MessageBus publishes a flat JSON object. This module
//! parses it with serde and builds the `AutoValue_StartGameParams` JNI object
//! consumed by `nativeAppBridgeV2StartGameWithParam`.
//!
//! Derived from Mocktail (https://github.com/komaruworld/mocktail),
//! Copyright 2026 komaruworld, under the Apache License, Version 2.0.
//! See NOTICE and LICENSES/Apache-2.0.txt. Changed for the Switch port.
use nxrs::alloc::{ffi::CString, string::String};
use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LaunchRequest {
    pub place_id: i64,
    pub user_id: i64,
    pub conversation_id: i64,
    pub referred_by_player_id: i64,
    pub game_instance_id: String,
    pub reserved_server_access_code: String,
    pub call_id: String,
    pub referral_page: String,
    pub access_code: String,
    pub link_code: String,
    pub launch_data: String,
    pub event_id: String,
    pub game_join_context: String,
    pub join_attempt_id: String,
    pub join_attempt_origin: String,
    pub iso_context: String,
}

pub fn parse(json: &[u8]) -> Option<LaunchRequest> {
    if json.is_empty() || json.len() > 64 * 1024 {
        return None;
    }
    let req: LaunchRequest = serde_json::from_slice(json).ok()?;
    if req.place_id <= 0
        || req.user_id < 0
        || req.conversation_id < 0
        || req.referred_by_player_id < 0
    {
        return None;
    }
    Some(req)
}

fn set_text(params: jni::JObject, field: &str, value: &str) -> Option<()> {
    let text = CString::new(value.as_bytes()).ok()?;
    jni::set_object_field(params, field, jni::new_utf8(&text));
    Some(())
}

/// Builds `AutoValue_StartGameParams` from a parsed launch request.
pub fn build_start_game_params(req: &LaunchRequest, init: jni::JObject) -> Option<jni::JObject> {
    if init.is_null() {
        return None;
    }
    let params = jni::new_instance("com/roblox/engine/jni/autovalue/AutoValue_StartGameParams");
    for field in ["surface", "platformParams", "deviceParams", "vrContext"] {
        let value = jni::get_object_field_value(init, field);
        jni::set_object_field(params, field, value);
    }
    let user_id = if req.user_id > 0 { req.user_id } else { jni::user_id() };
    jni::set_long_field_value(params, "placeId", req.place_id);
    jni::set_long_field_value(params, "userId", user_id);
    jni::set_long_field_value(params, "conversationId", req.conversation_id);
    jni::set_long_field_value(params, "referredByPlayerId", req.referred_by_player_id);
    // Mirrors Mocktail JoinRequestTypeFor; -1 is not a valid launch enum.
    let join_request_type: i32 = if req.conversation_id > 0 {
        6
    } else if req.user_id > 0 {
        1
    } else if !req.access_code.is_empty() || !req.link_code.is_empty() {
        2
    } else if !req.game_instance_id.is_empty() {
        3
    } else if !req.reserved_server_access_code.is_empty() {
        8
    } else {
        0
    };
    jni::set_int_field_value(params, "joinRequestType", join_request_type);
    jni::set_boolean_field_value(params, "isUnder13", 0);
    let username = jni::get_object_field_value(init, "username");
    let username = if username.is_null() {
        ""
    } else {
        unsafe { core::ffi::CStr::from_ptr(username.cast()) }
            .to_str()
            .unwrap_or("")
    };
    set_text(params, "username", username)?;
    set_text(params, "accessCode", &req.access_code)?;
    set_text(params, "callId", &req.call_id)?;
    set_text(params, "linkCode", &req.link_code)?;
    set_text(
        params,
        "reservedServerAccessCode",
        &req.reserved_server_access_code,
    )?;
    set_text(params, "gameId", &req.game_instance_id)?;
    set_text(params, "referralPage", &req.referral_page)?;
    set_text(params, "launchData", &req.launch_data)?;
    set_text(params, "gameJoinContext", &req.game_join_context)?;
    set_text(params, "eventId", &req.event_id)?;
    set_text(params, "joinAttemptId", &req.join_attempt_id)?;
    set_text(params, "joinAttemptOrigin", &req.join_attempt_origin)?;
    set_text(params, "isoContext", &req.iso_context)?;
    Some(params)
}
