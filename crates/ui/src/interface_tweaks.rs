//! Interface tweaks that enabled plugins switched on, published to widgets each frame.
use extensions::InterfaceTweak;
use std::collections::BTreeSet;
use std::sync::Arc;

const KEY: &str = "interface-tweaks";

thread_local! {
	static TWEAKS_CACHE: std::cell::RefCell<Option<(egui::Context, Arc<BTreeSet<InterfaceTweak>>)>> =
		const { std::cell::RefCell::new(None) };
}

/// Publishes this frame's tweaks for [`on`] to read.
pub(crate) fn publish(ctx: &egui::Context, tweaks: &Arc<BTreeSet<InterfaceTweak>>) {
	let unchanged = TWEAKS_CACHE.with(|cache| {
		let mut cache = cache.borrow_mut();
		if let Some((cached_ctx, cached_tweaks)) = &*cache
			&& cached_ctx == ctx
			&& Arc::ptr_eq(cached_tweaks, tweaks)
		{
			return true;
		}
		*cache = Some((ctx.clone(), tweaks.clone()));
		false
	});
	if !unchanged {
		ctx.data_mut(|data| data.insert_temp(egui::Id::unique(KEY), tweaks.clone()));
	}
}

/// Whether an enabled plugin or native module toggle switched `tweak` on.
pub(crate) fn on(ctx: &egui::Context, tweak: InterfaceTweak) -> bool {
	let plugin_on = TWEAKS_CACHE
		.with(|cache| {
			let cache = cache.borrow();
			let (cached_ctx, cached_tweaks) = cache.as_ref()?;
			(cached_ctx == ctx).then(|| cached_tweaks.contains(&tweak))
		})
		.unwrap_or_else(|| {
			ctx.data(|data| {
				data.get_temp::<Arc<BTreeSet<InterfaceTweak>>>(egui::Id::unique(KEY))
					.is_some_and(|tweaks| tweaks.contains(&tweak))
			})
		});
	plugin_on
		|| crate::power_modules::native_module_for_tweak(tweak)
			.is_some_and(|module| crate::power_modules::enabled(ctx, module))
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Checks that tweaks set on the client reach widgets through a full frame, and that
	/// clearing them switches them off on the next frame.
	#[test]
	fn client_frame_publishes_and_clears_plugin_tweaks() {
		let ctx = egui::Context::default();
		let mut view = crate::MessagingUi::default();
		let mut state = test_support::demo_state();
		let mut frame = |view: &mut crate::MessagingUi| {
			let output = ctx.run_ui(Default::default(), |ui| {
				view.show(ui, &mut state);
			});
			output.drop_without_applying_deltas();
		};
		frame(&mut view);
		assert!(!on(&ctx, InterfaceTweak::ExpandedRoles));
		view.set_interface_tweaks(
			[InterfaceTweak::ExpandedRoles, InterfaceTweak::PlainProfiles].into(),
		);
		frame(&mut view);
		assert!(on(&ctx, InterfaceTweak::ExpandedRoles));
		assert!(on(&ctx, InterfaceTweak::PlainProfiles));
		assert!(!on(&ctx, InterfaceTweak::StaticTypingIndicator));
		view.set_interface_tweaks(BTreeSet::new());
		frame(&mut view);
		assert!(!on(&ctx, InterfaceTweak::ExpandedRoles));
	}
}
