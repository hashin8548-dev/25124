        if readbacks.entity == Some(event.entity) {
            *readbacks
                .data
                .lock()
                .expect("owner-map readback mutex poisoned") = Some(event.data.clone());
        }
    }

    fn wait_for_owner_map_readback_device(
        render_device: Res<bevy::render::renderer::RenderDevice>,
        readbacks: Query<(), With<Readback>>,
        mut waited: Local<bool>,
    ) {
        if *waited || readbacks.is_empty() {
            return;
        }
        *waited = true;
        let wait_result = render_device.poll(bevy::render::render_resource::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(30)),
        });
        info!(
            "Owner-map readback device wait: extracted_readbacks={} result={:?}",
            readbacks.iter().count(),
            wait_result
        );
        if let Err(error) = wait_result {
            warn!("Owner-map readback device wait failed: {error}");
        }
    }

    fn trace_owner_map_readback_source(
        handles: Query<(&bevy::render::sync_world::MainEntity, &Readback)>,
        gpu_images: Res<
            bevy::render::render_asset::RenderAssets<bevy::render::texture::GpuImage>,
        >,
        mut frames: Local<u8>,
    ) {
        if *frames >= 8 {