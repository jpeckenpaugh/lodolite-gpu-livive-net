//! M3 acceptance gates for the deterministic debug wrapper.

use lodolite_gles::compute::ComputeUniforms;
use lodolite_gles::debug::{
    DebugContext, DebugMessage, DebugSeverity, DebugSource, DebugType, ObjectRef, MESSAGE_CAPACITY,
};
use lodolite_gles::*;

fn floats(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

fn quad_bytes(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<u8> {
    floats(&[
        x0, y0, x1, y0, x0, y1, // triangle 1
        x0, y1, x1, y0, x1, y1, // triangle 2
    ])
}

/// A complete, valid solid draw built entirely through logged calls.
fn setup_solid_draw(dbg: &mut DebugContext) -> (BufferId, VaoId, ProgramId) {
    let data = quad_bytes(0.0, 0.0, 8.0, 8.0);
    let buffer = dbg
        .call(|ctx| {
            let buffer = ctx.create_buffer();
            ctx.buffer_data(buffer, &data, Usage::Static)?;
            Ok(buffer)
        })
        .expect("create buffer");
    let vao = dbg
        .call(|ctx| {
            let vao = ctx.create_vao();
            ctx.vertex_attrib(vao, 0, buffer, 2, 8, 0, 0)?;
            Ok(vao)
        })
        .expect("create vao");
    let program = dbg
        .call(|ctx| {
            let program = ctx.create_program(BuiltinProgram::Solid);
            ctx.use_program(program)?;
            let projection = ortho_pixels(ctx.dimensions().0, ctx.dimensions().1);
            ctx.uniform_mat4(Uniform::Mvp, &projection)?;
            Ok(program)
        })
        .expect("create program");
    dbg.call(|ctx| ctx.bind_vao(vao)).expect("bind vao");
    dbg.call(|ctx| ctx.clear(ClearMask::COLOR, [0.0, 0.0, 0.0, 1.0], 1.0, 0))
        .expect("clear");
    (buffer, vao, program)
}

/// Handles that are live in another context and therefore foreign here.
fn foreign_handles() -> (ProgramId, TextureId, VaoId) {
    let mut other = DebugContext::new(2, 2).unwrap();
    let ctx = other.context_mut();
    let program = ctx.create_program(BuiltinProgram::Solid);
    let texture = ctx.create_texture_2d(1, 1, Format::Rgba8);
    let vao = ctx.create_vao();
    (program, texture, vao)
}

/// Assert the message at `index` has the stable error fields and exact text.
fn assert_error_message(dbg: &DebugContext, index: usize, seq: u64, id: u32, text: &str) {
    let message = dbg
        .messages()
        .get(index)
        .unwrap_or_else(|| panic!("missing message {index}"));
    assert_eq!(message.seq, seq);
    assert_eq!(message.source, DebugSource::Api);
    assert_eq!(message.kind, DebugType::Error);
    assert_eq!(message.id, id);
    assert_eq!(message.severity, DebugSeverity::High);
    assert_eq!(message.message, text);
}

#[test]
fn invalid_handle_appends_exactly_one_message() {
    let mut dbg = DebugContext::new(4, 4).unwrap();
    let (program, _, _) = foreign_handles();

    let result = dbg.call(|ctx| ctx.use_program(program));
    assert_eq!(result, Err(Error::InvalidHandle));
    assert_eq!(dbg.messages().len(), 1);
    let message = &dbg.messages()[0];
    assert_eq!(message.seq, 0);
    assert_eq!(message.source, DebugSource::Api);
    assert_eq!(message.kind, DebugType::Error);
    assert_eq!(message.id, 1);
    assert_eq!(message.severity, DebugSeverity::High);
    assert_eq!(message.message, "invalid handle");
}

#[test]
fn unsupported_format_appends_exact_message_and_survives_restore() {
    let mut dbg = DebugContext::new(8, 8).unwrap();
    let texture = dbg
        .context_mut()
        .create_texture_2d(4, 4, Format::Rgba8Srgb);
    let uniforms = ComputeUniforms {
        width: 4,
        height: 4,
        image: Some(texture),
        ..ComputeUniforms::default()
    };

    assert_eq!(
        dbg.call(|ctx| ctx.set_compute_uniforms(uniforms)),
        Err(Error::UnsupportedFormat)
    );
    assert_eq!(dbg.messages().len(), 1);
    assert_error_message(&dbg, 0, 0, 7, "unsupported format");
    assert!(dbg.has_error());
    assert_eq!(dbg.error_count(), 1);

    let snapshot = dbg.snapshot();
    let before = dbg.messages().to_vec();
    let mut restored = DebugContext::new(1, 1).unwrap();
    restored.restore(&snapshot).expect("restore");
    assert_eq!(restored.messages(), before.as_slice());
    assert!(restored.has_error());
    assert_eq!(restored.error_count(), 1);
    assert_eq!(restored.context().dimensions(), (8, 8));

    // Both streams continue with the same sequence and cumulative count.
    let original = dbg.call(|ctx| ctx.set_compute_uniforms(uniforms));
    let restored_next = restored.call(|ctx| ctx.set_compute_uniforms(uniforms));
    assert_eq!(original, Err(Error::UnsupportedFormat));
    assert_eq!(original, restored_next);
    assert_eq!(dbg.messages().len(), 2);
    assert_error_message(&dbg, 1, 1, 7, "unsupported format");
    assert_eq!(restored.messages(), dbg.messages());
    assert!(dbg.has_error());
    assert!(restored.has_error());
    assert_eq!(dbg.error_count(), 2);
    assert_eq!(restored.error_count(), 2);
}

#[test]
fn incomplete_framebuffer_appends_exact_message_and_survives_restore() {
    let mut dbg = DebugContext::new(8, 8).unwrap();
    let (large, fbo) = {
        let ctx = dbg.context_mut();
        let small = ctx.create_texture_2d(4, 4, Format::Rgba8);
        let large = ctx.create_texture_2d(8, 8, Format::Rgba8);
        let fbo = ctx.create_framebuffer();
        ctx.framebuffer_texture_2d(fbo, Attachment::Color0, small, 0, 0)
            .unwrap();
        (large, fbo)
    };

    assert_eq!(
        dbg.call(|ctx| ctx.framebuffer_texture_2d(fbo, Attachment::Color1, large, 0, 0)),
        Err(Error::IncompleteFramebuffer)
    );
    assert_eq!(dbg.messages().len(), 1);
    assert_error_message(&dbg, 0, 0, 11, "incomplete framebuffer");
    assert!(dbg.has_error());
    assert_eq!(dbg.error_count(), 1);

    let snapshot = dbg.snapshot();
    let before = dbg.messages().to_vec();
    let mut restored = DebugContext::new(1, 1).unwrap();
    restored.restore(&snapshot).expect("restore");
    assert_eq!(restored.messages(), before.as_slice());
    assert!(restored.has_error());
    assert_eq!(restored.error_count(), 1);
    assert_eq!(restored.context().dimensions(), (8, 8));

    let original =
        dbg.call(|ctx| ctx.framebuffer_texture_2d(fbo, Attachment::Color1, large, 0, 0));
    let restored_next =
        restored.call(|ctx| ctx.framebuffer_texture_2d(fbo, Attachment::Color1, large, 0, 0));
    assert_eq!(original, Err(Error::IncompleteFramebuffer));
    assert_eq!(original, restored_next);
    assert_eq!(dbg.messages().len(), 2);
    assert_error_message(&dbg, 1, 1, 11, "incomplete framebuffer");
    assert_eq!(restored.messages(), dbg.messages());
    assert!(dbg.has_error());
    assert!(restored.has_error());
    assert_eq!(dbg.error_count(), 2);
    assert_eq!(restored.error_count(), 2);
}

#[test]
fn valid_draw_appends_zero_messages() {
    let mut dbg = DebugContext::new(16, 16).unwrap();
    setup_solid_draw(&mut dbg);
    assert!(dbg.messages().is_empty());

    dbg.call(|ctx| ctx.draw_arrays(Mode::Triangles, 0, 6))
        .expect("valid draw");
    assert!(dbg.messages().is_empty());
    assert!(!dbg.has_error());
    assert_eq!(dbg.error_count(), 0);
}

#[test]
fn invalid_calls_have_strictly_increasing_seq() {
    let mut dbg = DebugContext::new(4, 4).unwrap();
    assert_eq!(
        dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        dbg.call(|ctx| ctx.set_scissor(0, 0, u32::MAX, 4)),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        dbg.call(|ctx| ctx.bind_texture(99, None)),
        Err(Error::InvalidParameter)
    );
    assert_eq!(
        dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
        Err(Error::InvalidDimensions)
    );

    let messages = dbg.messages();
    assert_eq!(messages.len(), 4);
    for (index, message) in messages.iter().enumerate() {
        assert_eq!(message.seq, index as u64);
    }
    let ids: Vec<u32> = messages.iter().map(|message| message.id).collect();
    assert_eq!(ids, vec![2, 2, 3, 2]);
    assert!(dbg.has_error());
    assert_eq!(dbg.error_count(), 4);
    let texts: Vec<&str> = messages
        .iter()
        .map(|message| message.message.as_str())
        .collect();
    assert_eq!(
        texts,
        vec![
            "invalid dimensions",
            "invalid dimensions",
            "invalid parameter",
            "invalid dimensions"
        ]
    );
}

#[test]
fn groups_and_labels_survive_snapshot_round_trip() {
    let mut dbg = DebugContext::new(8, 8).unwrap();
    let buffer = dbg.context_mut().create_buffer();
    dbg.push_group("frame 0");
    dbg.push_group("pass 0");
    dbg.label(ObjectRef::Buffer(buffer), "albedo");
    dbg.label(ObjectRef::Buffer(buffer), "albedo v2");
    dbg.pop_group();

    let snapshot = dbg.snapshot();
    assert_eq!(dbg.groups(), &["frame 0".to_string()]);
    assert_eq!(
        dbg.labels(),
        &[(ObjectRef::Buffer(buffer), "albedo v2".to_string())]
    );

    let mut restored = DebugContext::new(1, 1).unwrap();
    restored.restore(&snapshot).expect("restore");
    assert_eq!(restored.groups(), dbg.groups());
    assert_eq!(restored.labels(), dbg.labels());
    assert!(!restored.has_error());
    assert_eq!(restored.error_count(), 0);
    // The embedded context is restored byte-for-byte as well.
    assert_eq!(restored.context().dimensions(), (8, 8));
    assert_eq!(restored.snapshot(), snapshot);
}

#[test]
fn snapshot_restore_preserves_log_and_next_calls() {
    let mut dbg = DebugContext::new(8, 8).unwrap();
    setup_solid_draw(&mut dbg);
    assert_eq!(
        dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        dbg.call(|ctx| ctx.bind_texture(99, None)),
        Err(Error::InvalidParameter)
    );

    let snapshot = dbg.snapshot();
    let before: Vec<DebugMessage> = dbg.messages().to_vec();
    assert_eq!(before.len(), 2);

    let mut restored = DebugContext::new(1, 1).unwrap();
    restored.restore(&snapshot).expect("restore");
    assert_eq!(restored.messages(), before.as_slice());

    // The next command stream must behave identically on both contexts.
    let original_next = dbg.call(|ctx| ctx.bind_texture(99, None));
    let restored_next = restored.call(|ctx| ctx.bind_texture(99, None));
    assert_eq!(original_next, restored_next);
    assert_eq!(original_next, Err(Error::InvalidParameter));
    assert_eq!(dbg.messages(), restored.messages());
    assert_eq!(dbg.messages().last().map(|m| m.seq), Some(2));

    let original_next = dbg.call(|ctx| ctx.set_scissor(0, 0, u32::MAX, 4));
    let restored_next = restored.call(|ctx| ctx.set_scissor(0, 0, u32::MAX, 4));
    assert_eq!(original_next, restored_next);
    assert_eq!(dbg.messages(), restored.messages());
    assert_eq!(dbg.messages().last().map(|m| m.seq), Some(3));
}

#[test]
fn malformed_snapshot_is_rejected_without_corruption() {
    let mut dbg = DebugContext::new(8, 8).unwrap();
    dbg.push_group("keep");
    let buffer = dbg.context_mut().create_buffer();
    dbg.label(ObjectRef::Buffer(buffer), "keep");
    assert_eq!(
        dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
        Err(Error::InvalidDimensions)
    );
    let before: Vec<DebugMessage> = dbg.messages().to_vec();
    let groups = dbg.groups().to_vec();
    let labels = dbg.labels().to_vec();
    let snapshot = dbg.snapshot();

    let mut foreign = snapshot.clone();
    foreign[0] ^= 0xff;
    assert_eq!(dbg.restore(&foreign), Err(Error::InvalidSnapshot));
    assert_eq!(dbg.messages(), before.as_slice());
    assert_eq!(dbg.groups(), groups.as_slice());
    assert_eq!(dbg.labels(), labels.as_slice());

    let truncated = &snapshot[..snapshot.len() - 1];
    assert_eq!(dbg.restore(truncated), Err(Error::InvalidSnapshot));
    assert_eq!(dbg.messages(), before.as_slice());

    // Logging continues from the unchanged sequence counter.
    assert_eq!(
        dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(dbg.messages().last().map(|m| m.seq), Some(1));
    assert_eq!(dbg.messages().len(), before.len() + 1);
}

#[test]
fn ring_overflow_evicts_oldest_and_keeps_monotonic_seq() {
    let mut dbg = DebugContext::new(4, 4).unwrap();
    let extra = 5;
    for _ in 0..MESSAGE_CAPACITY + extra {
        assert_eq!(
            dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
            Err(Error::InvalidDimensions)
        );
    }

    let messages = dbg.messages();
    assert_eq!(messages.len(), MESSAGE_CAPACITY);
    assert_eq!(messages.first().map(|m| m.seq), Some(extra as u64));
    assert_eq!(
        messages.last().map(|m| m.seq),
        Some((MESSAGE_CAPACITY + extra - 1) as u64)
    );
    for (index, message) in messages.iter().enumerate() {
        assert_eq!(message.seq, (extra + index) as u64);
        assert_eq!(message.id, 2);
        assert_eq!(message.message, "invalid dimensions");
    }

    // Eviction does not reset the sequence counter.
    assert_eq!(
        dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
        Err(Error::InvalidDimensions)
    );
    assert_eq!(
        dbg.messages().last().map(|m| m.seq),
        Some((MESSAGE_CAPACITY + extra) as u64)
    );
    assert_eq!(dbg.messages().len(), MESSAGE_CAPACITY);
}

#[test]
fn error_flag_and_count_survive_overflow_and_restore() {
    let mut dbg = DebugContext::new(4, 4).unwrap();
    let extra = 5;
    for _ in 0..MESSAGE_CAPACITY + extra {
        assert_eq!(
            dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
            Err(Error::InvalidDimensions)
        );
    }
    assert!(dbg.has_error());
    assert_eq!(dbg.error_count(), (MESSAGE_CAPACITY + extra) as u64);
    assert_eq!(dbg.messages().len(), MESSAGE_CAPACITY);

    let snapshot = dbg.snapshot();
    let retained: Vec<DebugMessage> = dbg.messages().to_vec();
    let mut restored = DebugContext::new(1, 1).unwrap();
    restored.restore(&snapshot).expect("restore");
    assert!(restored.has_error());
    assert_eq!(restored.error_count(), dbg.error_count());
    assert_eq!(restored.messages(), retained.as_slice());

    // Both contexts continue the cumulative count and retained ring identically.
    let original = dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0));
    let restored_next = restored.call(|ctx| ctx.set_viewport(0, 0, 0, 0));
    assert_eq!(original, restored_next);
    assert!(dbg.has_error());
    assert!(restored.has_error());
    assert_eq!(dbg.error_count(), (MESSAGE_CAPACITY + extra + 1) as u64);
    assert_eq!(restored.error_count(), dbg.error_count());
    assert_eq!(restored.messages(), dbg.messages());
}

#[test]
fn clean_context_error_state_round_trips_and_continues() {
    let mut dbg = DebugContext::new(8, 8).unwrap();
    setup_solid_draw(&mut dbg);
    assert!(!dbg.has_error());
    assert_eq!(dbg.error_count(), 0);

    let snapshot = dbg.snapshot();
    let mut restored = DebugContext::new(1, 1).unwrap();
    restored.restore(&snapshot).expect("restore");
    assert!(!restored.has_error());
    assert_eq!(restored.error_count(), 0);

    // A restored clean context flags and counts the first error exactly once.
    assert_eq!(
        restored.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
        Err(Error::InvalidDimensions)
    );
    assert!(restored.has_error());
    assert_eq!(restored.error_count(), 1);
    assert!(!dbg.has_error());
    assert_eq!(dbg.error_count(), 0);
}

#[test]
fn malformed_error_flags_are_rejected_without_corruption() {
    let mut dbg = DebugContext::new(4, 4).unwrap();
    assert_eq!(
        dbg.call(|ctx| ctx.set_viewport(0, 0, 0, 0)),
        Err(Error::InvalidDimensions)
    );
    let before: Vec<DebugMessage> = dbg.messages().to_vec();
    let snapshot = dbg.snapshot();

    // Wrapper layout: magic (4), version (4), next_seq (8), then has_error (1).
    const FLAG_OFFSET: usize = 16;
    const COUNT_OFFSET: usize = 17;

    let mut bad_flag = snapshot.clone();
    bad_flag[FLAG_OFFSET] = 2;
    assert_eq!(dbg.restore(&bad_flag), Err(Error::InvalidSnapshot));
    assert_eq!(dbg.messages(), before.as_slice());
    assert!(dbg.has_error());
    assert_eq!(dbg.error_count(), 1);

    let mut inconsistent = snapshot.clone();
    inconsistent[FLAG_OFFSET] = 0;
    // Keep the existing cumulative count, which is non-zero here.
    assert_ne!(inconsistent[COUNT_OFFSET], 0);
    assert_eq!(dbg.restore(&inconsistent), Err(Error::InvalidSnapshot));

    let mut hidden_error = snapshot.clone();
    hidden_error[FLAG_OFFSET] = 0;
    hidden_error[COUNT_OFFSET] = 0;
    hidden_error[COUNT_OFFSET + 1] = 0;
    hidden_error[COUNT_OFFSET + 2] = 0;
    hidden_error[COUNT_OFFSET + 3] = 0;
    hidden_error[COUNT_OFFSET + 4] = 0;
    hidden_error[COUNT_OFFSET + 5] = 0;
    hidden_error[COUNT_OFFSET + 6] = 0;
    hidden_error[COUNT_OFFSET + 7] = 0;
    assert_eq!(dbg.restore(&hidden_error), Err(Error::InvalidSnapshot));

    assert_eq!(dbg.messages(), before.as_slice());
    assert!(dbg.has_error());
    assert_eq!(dbg.error_count(), 1);
}
