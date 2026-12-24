//! One bounded "start a thread" request at a time, from a message or from the channel header.
use crate::dialog;
use client_core::{Command, State, channel_actions::Action};
use model::Id;

struct Request {
	channel: Id,
	/// The message the thread hangs off, when it was started from one.
	message: Option<Id>,
	name: String,
	private: bool,
	invitable: bool,
	auto_archive_duration: u32,
	starter_content: String,
	submitted: bool,
}

/// First line of the starter message, collapsed whitespace, cut at a word boundary near 60 chars.
pub(crate) fn suggested_name(text: &str) -> String {
	let line = text
		.lines()
		.map(str::trim)
		.find(|line| !line.is_empty())
		.unwrap_or_default();
	let words: Vec<&str> = line.split_whitespace().collect();
	let mut out = String::new();
	for word in words {
		let next = out.chars().count() + word.chars().count() + usize::from(!out.is_empty());
		if next > 60 {
			break;
		}
		if !out.is_empty() {
			out.push(' ');
		}
		out.push_str(word);
	}
	if out.is_empty() {
		line.chars().take(60).collect()
	} else {
		out
	}
}

#[derive(Default)]
pub(crate) struct ThreadCreateUi {
	request: Option<Request>,
	generation: u64,
}

impl ThreadCreateUi {
	/// Opens the editor for `channel`, optionally starting from one of its messages.
	pub fn open(&mut self, channel: Id, message: Option<Id>, name: String) {
		self.request = Some(Request {
			channel,
			message,
			name: name.chars().take(100).collect(),
			private: false,
			invitable: true,
			auto_archive_duration: 4320,
			starter_content: String::new(),
			submitted: false,
		});
	}
	pub fn show(&mut self, ctx: &egui::Context, state: &mut State, commands: &mut Vec<Command>) {
		if self.generation != state.generation {
			self.generation = state.generation;
			self.request = None;
			return;
		}
		let Some(request) = &mut self.request else {
			return;
		};
		let channel = request.channel;
		let can_private = request.message.is_none() && state.can_create_private_thread(channel);
		let can_public = state.can_create_thread(channel);
		if !can_public && !can_private && !request.submitted {
			self.request = None;
			return;
		}
		if !can_public && can_private {
			request.private = true;
		}
		if request.message.is_some() || !can_private {
			request.private = false;
		}
		if request.submitted && state.channel_action_succeeded(channel) {
			// The reducer admitted the new thread; open it like Discord does.
			let name = request.name.trim().to_owned();
			let created = state
				.channels
				.iter()
				.filter(|c| {
					c.parent_id == Some(channel)
						&& matches!(c.kind, 10..=12)
						&& if let Some(m) = request.message {
							c.id == m
						} else {
							c.name.trim() == name
						}
				})
				.map(|c| c.id)
				.max();
			self.request = None;
			if let Some(id) = created
				&& let Some(command) = state.select(id)
			{
				commands.push(command);
			}
			return;
		}
		let mut close = false;
		let result = dialog::Dialog::new(
			("create-thread", channel),
			crate::i18n::translate("thread-create-show-create-thread"),
		)
		.subtitle(crate::i18n::translate_if_key(if request.private {
			"thread-create-private-hint"
		} else if request.message.is_some() {
			"thread-create-show-the-selected-message-starts-the-thread-everyone-who-can-see"
		} else {
			"thread-create-show-everyone-who-can-see-this-channel-can-see-the-thread"
		}))
		.width(440.0)
		.show(ctx, |d| {
			d.content(|ui| {
				let label = dialog::label(ui, "thread-create-show-thread-name");
				let input = dialog::input(
					ui,
					egui::TextEdit::singleline(&mut request.name)
						.align(egui::Align2::LEFT_CENTER)
						.char_limit(100),
				)
				.labelled_by(label.id);
				if input.changed() {
					request.name.shrink_to_fit();
				}
				ui.add_space(10.0);
				let archive_label = dialog::label(ui, "thread-create-auto-archive");
				let archive_text = |minutes: u32| match minutes {
					60 => crate::i18n::translate("thread-create-archive-1h"),
					1440 => crate::i18n::translate("thread-create-archive-24h"),
					10080 => crate::i18n::translate("thread-create-archive-1w"),
					_ => crate::i18n::translate("thread-create-archive-3d"),
				};
				crate::design::Select::from_id_salt(("thread-archive", channel))
					.width(ui.available_width())
					.selected_text(archive_text(request.auto_archive_duration))
					.show_ui(ui, |ui| {
						for minutes in client_core::channel_actions::HIDE_AFTER {
							ui.selectable_value(
								&mut request.auto_archive_duration,
								minutes,
								archive_text(minutes),
							);
						}
					})
					.response
					.labelled_by(archive_label.id);
				if can_private {
					ui.add_space(10.0);
					ui.add_enabled(
						can_public,
						egui::Checkbox::new(
							&mut request.private,
							crate::i18n::translate("thread-create-private"),
						),
					);
					if request.private {
						ui.checkbox(
							&mut request.invitable,
							crate::i18n::translate("thread-create-invitable"),
						);
					}
				}
				if request.message.is_none() {
					ui.add_space(10.0);
					let starter_label = dialog::label(ui, "thread-create-starter-message");
					let starter = dialog::input(
						ui,
						egui::TextEdit::multiline(&mut request.starter_content)
							.desired_rows(2)
							.hint_text(crate::i18n::translate("thread-create-starter-hint"))
							.char_limit(client_core::MAX_CONTENT),
					)
					.labelled_by(starter_label.id);
					if starter.changed() {
						request.starter_content.shrink_to_fit();
					}
				}
				if let Some(error) = state
					.channel_action_status(channel)
					.filter(|_| !state.channel_action_succeeded(channel))
				{
					dialog::notice(ui, dialog::Level::Error, error);
				}
			});
			d.footer(|ui| {
				ui.add_enabled_ui(
					!state.channel_action_pending()
						&& (state.demo || state.gateway_connected)
						&& client_core::channel_actions::valid_name(&request.name),
					|ui| {
						if dialog::action(ui, "thread-create-show-create", dialog::Action::Primary)
							.clicked()
						{
							let starter_content = (request.message.is_none()
								&& !request.starter_content.trim().is_empty())
							.then(|| request.starter_content.trim().to_owned());
							let action = Action::CreateThread {
								name: request.name.trim().to_owned(),
								message: request.message,
								private: request.private,
								invitable: if request.private {
									request.invitable
								} else {
									true
								},
								auto_archive_duration: request.auto_archive_duration,
								starter_content,
							};
							if let Some(command) = state.request_channel_action(channel, action) {
								commands.push(command);
								request.submitted = true;
							}
						}
					},
				);
				close = dialog::action(ui, "thread-create-show-cancel", dialog::Action::Neutral)
					.clicked();
			});
		});
		if close || result.close {
			self.request = None;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn thread_create_suggested_name_bounds_length_and_cuts_words() {
		let text = "This is a very long first line of a message that will exceed sixty characters easily when words are counted";
		let suggested = suggested_name(text);
		assert!(suggested.len() <= 60);
		assert_eq!(
			suggested,
			"This is a very long first line of a message that will exceed"
		);
	}

	#[test]
	fn thread_create_suggested_name_handles_short_and_empty_text() {
		assert_eq!(
			suggested_name("   Hello world!  \nSecond line"),
			"Hello world!"
		);
		assert_eq!(suggested_name(""), "");
	}
}
