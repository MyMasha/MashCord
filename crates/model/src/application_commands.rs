//! Bounded received application-command schemas and values validated against those schemas.
use crate::Id;
use serde::{Deserialize, Deserializer, Serialize};
use std::{
	collections::{BTreeMap, BTreeSet},
	sync::Arc,
};

pub const MAX_COMMANDS: usize = 2000;
pub const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024 - 1024;
pub const MAX_SUBMISSION_BYTES: usize = 256 * 1024;
pub const MAX_PERMISSION_OVERWRITES: usize = 100;
pub const MAX_COMMAND_BYTES: usize = 128 * 1024;
pub const MAX_AUTOCOMPLETE_CHOICES: usize = 25;
pub const CHAT_INPUT: u8 = 1;
pub const USER: u8 = 2;
pub const MESSAGE: u8 = 3;
const MAX_OPTION_NODES: usize = 1024;
const MAX_METADATA_VALUES: usize = 16;
const SAFE_INTEGER: i64 = 9_007_199_254_740_991;

fn chat_input() -> u8 {
	CHAT_INPUT
}
fn null_chat_input<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
	Ok(Option::<u8>::deserialize(d)?.unwrap_or(CHAT_INPUT))
}
fn null_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(
	d: D,
) -> Result<T, D::Error> {
	Option::<T>::deserialize(d).map(Option::unwrap_or_default)
}
fn is_false(value: &bool) -> bool {
	!value
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Command {
	pub id: Id,
	pub version: Id,
	pub application_id: Id,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub guild_id: Option<Id>,
	#[serde(
		rename = "type",
		default = "chat_input",
		deserialize_with = "null_chat_input"
	)]
	pub kind: u8,
	pub name: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name_default: Option<String>,
	#[serde(default, deserialize_with = "null_default")]
	pub description: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub description_default: Option<String>,
	#[serde(
		default,
		deserialize_with = "null_default",
		skip_serializing_if = "Vec::is_empty"
	)]
	pub options: Vec<CommandOption>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub contexts: Option<Vec<u8>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub integration_types: Option<Vec<u8>>,
	/// Bounded raw JSON object received from Discord, echoed back in `data.application_command`.
	#[serde(skip)]
	pub raw: String,
	#[serde(skip)]
	pub application_name: String,
	#[serde(skip)]
	pub application_icon: Option<String>,
	#[serde(skip)]
	pub default_member_permissions: Option<u128>,
	#[serde(skip)]
	pub permissions: CommandPermissions,
	#[serde(skip)]
	pub application_permissions: Arc<CommandPermissions>,
	/// True when this command was merged exclusively from `/users/@me/application-command-index`.
	#[serde(skip)]
	pub user_installed: bool,
}

/// Account-index overrides; `user` applies only to the current account.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandPermissions {
	pub user: Option<bool>,
	pub roles: BTreeMap<Id, bool>,
	pub channels: BTreeMap<Id, bool>,
}
impl CommandPermissions {
	pub fn valid(&self) -> bool {
		self.roles.len() + self.channels.len() <= MAX_PERMISSION_OVERWRITES
			&& self
				.roles
				.keys()
				.chain(self.channels.keys())
				.all(|id| id.0 != 0)
	}
	pub fn bytes(&self) -> usize {
		// Include conservative B-tree node allocation allowances, not just entries.
		size_of::<Self>()
			+ [&self.roles, &self.channels]
				.into_iter()
				.map(|map| map.len() * 64 + usize::from(!map.is_empty()) * 512)
				.sum::<usize>()
	}
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CommandOption {
	#[serde(rename = "type")]
	pub kind: u8,
	pub name: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub name_default: Option<String>,
	#[serde(default, deserialize_with = "null_default")]
	pub description: String,
	#[serde(
		default,
		deserialize_with = "null_default",
		skip_serializing_if = "is_false"
	)]
	pub required: bool,
	#[serde(
		default,
		deserialize_with = "null_default",
		skip_serializing_if = "is_false"
	)]
	pub autocomplete: bool,
	#[serde(
		default,
		deserialize_with = "null_default",
		skip_serializing_if = "Vec::is_empty"
	)]
	pub options: Vec<CommandOption>,
	#[serde(
		default,
		deserialize_with = "null_default",
		skip_serializing_if = "Vec::is_empty"
	)]
	pub choices: Vec<Choice>,
	#[serde(
		default,
		deserialize_with = "null_default",
		skip_serializing_if = "Vec::is_empty"
	)]
	pub channel_types: Vec<u8>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_value: Option<f64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_value: Option<f64>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub min_length: Option<u16>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub max_length: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
	pub name: String,
	pub value: Value,
}
impl Choice {
	pub fn bytes(&self) -> usize {
		size_of::<Self>() + self.name.capacity() + self.value.heap_bytes()
	}
	pub fn valid(&self) -> bool {
		!self.name.is_empty()
			&& description(&self.name)
			&& match &self.value {
				Value::String(s) => s.len() <= 24_000 && s.chars().count() <= 6000,
				Value::Integer(n) => (-SAFE_INTEGER..=SAFE_INTEGER).contains(n),
				Value::Number(n) => n.is_finite() && n.abs() <= SAFE_INTEGER as f64,
				Value::Boolean(_) => false,
			}
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
	String(String),
	Integer(i64),
	Number(f64),
	Boolean(bool),
}
impl Value {
	fn number(&self) -> Option<f64> {
		match self {
			Self::Integer(n) => Some(*n as f64),
			Self::Number(n) => Some(*n),
			_ => None,
		}
	}
	fn heap_bytes(&self) -> usize {
		match self {
			Self::String(s) => s.capacity(),
			_ => 0,
		}
	}
	fn wire_bytes(&self) -> usize {
		match self {
			Self::String(s) => text_bytes(s),
			_ => 32,
		}
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Argument {
	#[serde(rename = "type")]
	pub kind: u8,
	pub name: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub value: Option<Value>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub options: Vec<Argument>,
	#[serde(default, skip_serializing_if = "is_false")]
	pub focused: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Invocation {
	pub command: Command,
	pub options: Vec<Argument>,
}

fn slash_name(value: &str) -> bool {
	!value.is_empty()
		&& value.len() <= 128
		&& value.chars().count() <= 32
		&& value.chars().all(|c| !c.is_control() && !c.is_whitespace())
}
fn context_name(value: &str) -> bool {
	!value.trim().is_empty()
		&& value.len() <= 128
		&& value.chars().count() <= 32
		&& !value.chars().any(char::is_control)
}
fn command_name(value: &str, kind: u8) -> bool {
	if kind == CHAT_INPUT {
		slash_name(value)
	} else {
		context_name(value)
	}
}
fn description(value: &str) -> bool {
	value.len() <= 400
		&& value.chars().count() <= 100
		&& !value
			.chars()
			.any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}
fn metadata(values: &Option<Vec<u8>>) -> bool {
	values.as_ref().is_none_or(|values| {
		values.len() <= MAX_METADATA_VALUES
			&& values
				.iter()
				.enumerate()
				.all(|(i, value)| !values[..i].contains(value))
	})
}
fn attachment_index(value: &Value) -> Option<usize> {
	match value {
		Value::String(s) => s
			.parse::<usize>()
			.ok()
			.filter(|i| *i < 10 && i.to_string() == *s),
		Value::Integer(n) => usize::try_from(*n).ok().filter(|i| *i < 10),
		_ => None,
	}
}
// JSON strings escape each byte by at most six bytes. Conservative estimates avoid
// adding a JSON dependency to the model; the transport checks the encoded body too.
fn text_bytes(value: &str) -> usize {
	value.len().saturating_mul(6).saturating_add(2)
}

impl CommandOption {
	/// Unlocalized Discord option name for `POST /interactions`, falling back to `name`.
	pub fn canonical_name(&self) -> &str {
		self.name_default
			.as_deref()
			.filter(|s| !s.is_empty())
			.unwrap_or(&self.name)
	}
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.name.capacity()
			+ self.name_default.as_ref().map_or(0, String::capacity)
			+ self.description.capacity()
			+ self.options.capacity() * size_of::<Self>()
			+ self
				.options
				.iter()
				.map(|o| o.bytes() - size_of::<Self>())
				.sum::<usize>()
			+ self.choices.capacity() * size_of::<Choice>()
			+ self
				.choices
				.iter()
				.map(|c| c.name.capacity() + c.value.heap_bytes())
				.sum::<usize>()
			+ self.channel_types.capacity()
	}
	fn wire_bytes(&self) -> usize {
		384 + text_bytes(&self.name)
			+ text_bytes(&self.description)
			+ self.options.iter().map(Self::wire_bytes).sum::<usize>()
			+ self
				.choices
				.iter()
				.map(|c| 64 + text_bytes(&c.name) + c.value.wire_bytes())
				.sum::<usize>()
	}
	fn choice_value_valid(&self, value: &Value) -> bool {
		match (self.kind, value) {
			(3, Value::String(s)) => s.len() <= 24_000 && s.chars().count() <= 6000,
			(4, Value::Integer(n)) => (-SAFE_INTEGER..=SAFE_INTEGER).contains(n),
			(10, Value::Integer(_) | Value::Number(_)) => value
				.number()
				.is_some_and(|n| n.is_finite() && n.abs() <= SAFE_INTEGER as f64),
			_ => false,
		}
	}
	fn matches_choice(&self, value: &Value) -> bool {
		self.choices.iter().any(|choice| {
			choice.value == *value
				|| choice
					.value
					.number()
					.zip(value.number())
					.is_some_and(|(a, b)| a == b)
		})
	}
	fn value_valid(&self, value: &Value) -> bool {
		if !self.choices.is_empty() {
			return self.choice_value_valid(value) && self.matches_choice(value);
		}
		let typed = match (self.kind, value) {
			(3, Value::String(s)) => {
				s.len() <= 24_000
					&& (!self.required || !s.is_empty())
					&& s.chars().count() >= usize::from(self.min_length.unwrap_or(0))
					&& s.chars().count() <= usize::from(self.max_length.unwrap_or(6000))
			}
			(4, Value::Integer(n)) => (-SAFE_INTEGER..=SAFE_INTEGER).contains(n),
			(5, Value::Boolean(_)) => true,
			(6..=9, Value::String(s)) => s.parse::<Id>().is_ok(),
			(10, Value::Integer(_) | Value::Number(_)) => value
				.number()
				.is_some_and(|n| n.is_finite() && n.abs() <= SAFE_INTEGER as f64),
			(11, _) => attachment_index(value).is_some(),
			_ => false,
		};
		typed
			&& value.number().is_none_or(|n| {
				self.min_value.is_none_or(|min| n >= min)
					&& self.max_value.is_none_or(|max| n <= max)
			})
	}
	/// Why a typed composer value cannot be submitted, or `None` for an acceptable value.
	/// An empty value is acceptable here; required-but-missing is a submission concern.
	pub fn problem(&self, text: &str) -> Option<String> {
		if text.is_empty() {
			return None;
		}
		fn bound(n: f64) -> String {
			if n.fract() == 0.0 && n.abs() < 1e15 {
				format!("{}", n as i64)
			} else {
				format!("{n}")
			}
		}
		let value = match self.kind {
			3 | 6..=9 => Value::String(text.to_owned()),
			4 => match text.parse::<i64>() {
				Ok(n) => Value::Integer(n),
				Err(_) => return Some("Enter a whole number".into()),
			},
			5 => match text.parse::<bool>() {
				Ok(b) => Value::Boolean(b),
				Err(_) => return Some("Choose true or false".into()),
			},
			10 => match text.parse::<f64>() {
				Ok(n) if n.is_finite() => Value::Number(n),
				_ => return Some("Enter a number".into()),
			},
			11 => {
				let value = Value::String(text.to_owned());
				return if attachment_index(&value).is_some() {
					None
				} else {
					Some("Choose a file to attach".into())
				};
			}
			_ => return Some("This option is unsupported".into()),
		};
		if matches!(self.kind, 6..=9) && text.parse::<Id>().is_err() {
			return Some("Choose from the list or enter an ID".into());
		}
		if self.choices.is_empty() && self.kind == 3 {
			let count = text.chars().count();
			let min = usize::from(self.min_length.unwrap_or(0));
			let max = usize::from(self.max_length.unwrap_or(6000));
			if count < min || count > max {
				return Some(match (self.min_length, self.max_length) {
					(Some(min), Some(max)) => format!("Use between {min} and {max} characters"),
					(Some(min), None) => format!("Use at least {min} characters"),
					_ => format!("Use at most {max} characters"),
				});
			}
		}
		if self.choices.is_empty()
			&& let Some(n) = value.number()
			&& (self.min_value.is_some_and(|min| n < min)
				|| self.max_value.is_some_and(|max| n > max))
		{
			return Some(match (self.min_value, self.max_value) {
				(Some(min), Some(max)) => {
					format!("Enter a value between {} and {}", bound(min), bound(max))
				}
				(Some(min), None) => format!("Enter at least {}", bound(min)),
				(None, Some(max)) => format!("Enter at most {}", bound(max)),
				(None, None) => unreachable!(),
			});
		}
		if !self.value_valid(&value) {
			return Some(if self.choices.is_empty() {
				"Value does not match this option's limits".into()
			} else {
				"Choose one of the listed options".into()
			});
		}
		None
	}
	fn parse(&self, text: &str) -> Result<Value, &'static str> {
		if text.len() > 24_000 {
			return Err("Command value exceeds its byte limit");
		}
		let value = match self.kind {
			3 | 6..=9 | 11 => Value::String(text.to_owned()),
			4 => Value::Integer(text.parse().map_err(|_| "Enter a whole number")?),
			5 => Value::Boolean(text.parse().map_err(|_| "Choose true or false")?),
			10 => Value::Number(text.parse().map_err(|_| "Enter a finite number")?),
			_ => return Err("This command option is unsupported"),
		};
		if !self.value_valid(&value) {
			return Err(if self.kind == 11 {
				"Choose a file to attach"
			} else {
				"Command value does not match its choices or limits"
			});
		}
		Ok(value)
	}
}

fn valid_options(options: &[CommandOption], depth: usize, nodes: &mut usize) -> bool {
	if depth > 2 || options.len() > 25 {
		return false;
	}
	let mut names = BTreeSet::new();
	let branches = options.iter().any(|o| o.kind <= 2);
	for option in options {
		*nodes += 1;
		if *nodes > MAX_OPTION_NODES
			|| !slash_name(&option.name)
			|| !option.name_default.as_deref().is_none_or(slash_name)
			|| !description(&option.description)
			|| !names.insert(&option.name)
			|| !(1..=11).contains(&option.kind)
			|| branches != (option.kind <= 2)
			|| option.choices.len() > 25
			|| option.channel_types.len() > 32
			|| !option.min_value.is_none_or(f64::is_finite)
			|| !option.max_value.is_none_or(f64::is_finite)
			|| option
				.min_value
				.zip(option.max_value)
				.is_some_and(|(a, b)| a > b)
			|| option.min_length.is_some_and(|v| v > 6000)
			|| option.max_length.is_some_and(|v| v > 6000)
			|| option
				.min_length
				.zip(option.max_length)
				.is_some_and(|(a, b)| a > b)
		{
			return false;
		}
		if option.kind <= 2 {
			if option.required
				|| option.autocomplete
				|| !option.choices.is_empty()
				|| !option.channel_types.is_empty()
				|| option.min_value.is_some()
				|| option.max_value.is_some()
				|| option.min_length.is_some()
				|| option.max_length.is_some()
				|| option.kind == 2 && (depth != 0 || option.options.iter().any(|o| o.kind != 1))
				|| option.kind == 1 && option.options.iter().any(|o| o.kind <= 2)
				|| !valid_options(&option.options, depth + 1, nodes)
			{
				return false;
			}
		} else {
			if !option.options.is_empty()
				|| option.autocomplete
					&& (!matches!(option.kind, 3 | 4 | 10) || !option.choices.is_empty())
				|| !option.choices.is_empty() && !matches!(option.kind, 3 | 4 | 10)
				|| !option.channel_types.is_empty() && option.kind != 7
				|| (option.min_value.is_some() || option.max_value.is_some())
					&& !matches!(option.kind, 4 | 10)
				|| (option.min_length.is_some() || option.max_length.is_some()) && option.kind != 3
			{
				return false;
			}
			for choice in &option.choices {
				if !description(&choice.name) || !option.choice_value_valid(&choice.value) {
					return false;
				}
			}
		}
	}
	true
}

impl Command {
	/// Unlocalized Discord command name for `POST /interactions`, falling back to `name`.
	pub fn canonical_name(&self) -> &str {
		self.name_default
			.as_deref()
			.filter(|s| !s.is_empty())
			.unwrap_or(&self.name)
	}
	/// Heap and inline bytes owned directly by this command, excluding shared `application_permissions`.
	pub fn own_bytes(&self) -> usize {
		size_of::<Self>()
			+ self.name.capacity()
			+ self.name_default.as_ref().map_or(0, String::capacity)
			+ self.description.capacity()
			+ self
				.description_default
				.as_ref()
				.map_or(0, String::capacity)
			+ self.raw.capacity()
			+ self.application_name.capacity()
			+ self.application_icon.as_ref().map_or(0, String::capacity)
			+ self.permissions.bytes()
			- size_of::<CommandPermissions>()
			+ self.options.capacity() * size_of::<CommandOption>()
			+ self
				.options
				.iter()
				.map(|o| o.bytes() - size_of::<CommandOption>())
				.sum::<usize>()
			+ self.contexts.as_ref().map_or(0, Vec::capacity)
			+ self.integration_types.as_ref().map_or(0, Vec::capacity)
	}
	/// Conservative byte footprint of this command including its application permissions.
	pub fn bytes(&self) -> usize {
		self.own_bytes() + self.application_permissions.bytes()
	}
	pub fn wire_bytes(&self) -> usize {
		if !self.raw.is_empty() {
			self.raw.len()
		} else {
			512 + text_bytes(&self.name)
				+ text_bytes(&self.description)
				+ self
					.options
					.iter()
					.map(CommandOption::wire_bytes)
					.sum::<usize>()
		}
	}
	pub fn valid(&self) -> bool {
		self.id.0 != 0
			&& self.version.0 != 0
			&& self.application_id.0 != 0
			&& self.guild_id.is_none_or(|id| id.0 != 0)
			&& matches!(self.kind, CHAT_INPUT | USER | MESSAGE)
			&& command_name(&self.name, self.kind)
			&& self
				.name_default
				.as_deref()
				.is_none_or(|value| command_name(value, self.kind))
			&& description(&self.description)
			&& self.description_default.as_deref().is_none_or(description)
			&& self.raw.len() <= MAX_COMMAND_BYTES
			&& self.application_name.len() <= 400
			&& !self.application_name.chars().any(char::is_control)
			&& self
				.application_icon
				.as_deref()
				.is_none_or(crate::valid_avatar_hash)
			&& metadata(&self.contexts)
			&& metadata(&self.integration_types)
			&& self.permissions.valid()
			&& self.application_permissions.valid()
			&& if self.kind == CHAT_INPUT {
				valid_options(&self.options, 0, &mut 0)
			} else {
				self.options.is_empty()
			} && self.bytes() <= MAX_COMMAND_BYTES
			&& self.wire_bytes() <= MAX_COMMAND_BYTES
	}
	pub fn options_at(&self, path: &[String]) -> Result<&[CommandOption], &'static str> {
		if self.kind != CHAT_INPUT {
			return Err("Context commands do not take slash options");
		}
		if path.len() > 2 {
			return Err("Invalid subcommand path");
		}
		let mut options = self.options.as_slice();
		let mut last_kind = 0u8;
		for part in path {
			let option = options
				.iter()
				.find(|o| o.name == *part && o.kind <= 2)
				.ok_or("This subcommand is no longer available")?;
			last_kind = option.kind;
			options = &option.options;
		}
		if last_kind == 2 || options.iter().any(|o| o.kind <= 2) {
			return Err("Choose a subcommand");
		}
		Ok(options)
	}
	pub fn invocation(
		&self,
		path: &[String],
		values: &[(String, String)],
	) -> Result<Invocation, &'static str> {
		if !self.valid() || self.kind != CHAT_INPUT || values.len() > 25 {
			return Err("Invalid command schema or too many values");
		}
		let schema = self.options_at(path)?;
		let mut seen = BTreeSet::new();
		for (name, _) in values {
			if !seen.insert(name) || !schema.iter().any(|o| o.name == *name) {
				return Err("Unknown or repeated command option");
			}
		}
		let mut options = Vec::new();
		for option in schema {
			let value = values
				.iter()
				.find(|(name, value)| *name == option.name && !value.is_empty());
			let Some((_, value)) = value else {
				if option.required {
					return Err("Complete every required command option");
				}
				continue;
			};
			options.push(Argument {
				kind: option.kind,
				name: option.name.clone(),
				value: Some(option.parse(value)?),
				options: Vec::new(),
				focused: false,
			});
		}
		for depth in (0..path.len()).rev() {
			let mut branch = &self.options;
			for part in &path[..depth] {
				branch = &branch.iter().find(|o| o.name == *part).unwrap().options;
			}
			let selected = branch.iter().find(|o| o.name == path[depth]).unwrap();
			options = vec![Argument {
				kind: selected.kind,
				name: selected.name.clone(),
				value: None,
				options,
				focused: false,
			}];
		}
		let invocation = Invocation {
			command: self.clone(),
			options,
		};
		if !invocation.valid() {
			return Err("Command submission exceeds its limits");
		}
		Ok(invocation)
	}
	/// Builds the Type 4 autocomplete `data.options` tree for one focused autocomplete option.
	pub fn autocomplete_options(
		&self,
		path: &[String],
		values: &[(String, String)],
		focused_option: &str,
	) -> Result<Vec<Argument>, &'static str> {
		if !self.valid() || self.kind != CHAT_INPUT || values.len() > 25 {
			return Err("Invalid command schema or too many values");
		}
		let schema = self.options_at(path)?;
		let target = schema
			.iter()
			.find(|o| {
				o.autocomplete
					&& matches!(o.kind, 3 | 4 | 10)
					&& (o.name == focused_option
						|| o.name_default.as_deref() == Some(focused_option))
			})
			.ok_or("This option does not support autocomplete")?;
		let mut options = Vec::new();
		for option in schema {
			let raw_value = values
				.iter()
				.find(|(name, _)| {
					*name == option.name || option.name_default.as_deref() == Some(name.as_str())
				})
				.map(|(_, value)| value.as_str());
			if option.name == target.name {
				let typed = raw_value.unwrap_or("");
				if typed.len() > 24_000 {
					return Err("Autocomplete query exceeds its byte limit");
				}
				options.push(Argument {
					kind: option.kind,
					name: option.canonical_name().to_owned(),
					value: Some(Value::String(typed.to_owned())),
					options: Vec::new(),
					focused: true,
				});
			} else if let Some(text) = raw_value
				&& !text.is_empty()
				&& let Ok(parsed) = option.parse(text)
			{
				options.push(Argument {
					kind: option.kind,
					name: option.canonical_name().to_owned(),
					value: Some(parsed),
					options: Vec::new(),
					focused: false,
				});
			}
		}
		for depth in (0..path.len()).rev() {
			let mut branch = &self.options;
			for part in &path[..depth] {
				branch = &branch.iter().find(|o| o.name == *part).unwrap().options;
			}
			let selected = branch.iter().find(|o| o.name == path[depth]).unwrap();
			options = vec![Argument {
				kind: selected.kind,
				name: selected.canonical_name().to_owned(),
				value: None,
				options,
				focused: false,
			}];
		}
		if self.wire_bytes() + options.iter().map(Argument::wire_bytes).sum::<usize>() + 1024
			> MAX_SUBMISSION_BYTES
		{
			return Err("Autocomplete request exceeds its limits");
		}
		Ok(options)
	}
}

fn arguments_valid(schema: &[CommandOption], values: &[Argument]) -> bool {
	if values.len() > 25 || schema.iter().any(|o| o.kind <= 2) && values.len() != 1 {
		return false;
	}
	let mut names = BTreeSet::new();
	for value in values {
		let Some(option) = schema.iter().find(|o| {
			(o.name == value.name || o.name_default.as_deref() == Some(value.name.as_str()))
				&& o.kind == value.kind
		}) else {
			return false;
		};
		if !names.insert(&option.name) || value.focused {
			return false;
		}
		if option.kind <= 2 {
			if value.value.is_some()
				|| (option.kind == 2 && option.options.is_empty())
				|| !arguments_valid(&option.options, &value.options)
			{
				return false;
			}
		} else if !value.options.is_empty()
			|| !value.value.as_ref().is_some_and(|v| option.value_valid(v))
		{
			return false;
		}
	}
	schema.iter().all(|o| {
		!o.required
			|| values
				.iter()
				.any(|v| v.name == o.name || o.name_default.as_deref() == Some(v.name.as_str()))
	})
}
impl Argument {
	pub fn wire_bytes(&self) -> usize {
		64 + text_bytes(&self.name)
			+ self.value.as_ref().map_or(0, Value::wire_bytes)
			+ self.options.iter().map(Self::wire_bytes).sum::<usize>()
	}
	fn collect_attachments(&self, out: &mut Vec<usize>) {
		if self.kind == 11
			&& let Some(value) = &self.value
			&& let Some(index) = attachment_index(value)
		{
			out.push(index);
		}
		for child in &self.options {
			child.collect_attachments(out);
		}
	}
}
impl Invocation {
	pub fn valid(&self) -> bool {
		self.command.valid()
			&& self.command.kind == CHAT_INPUT
			&& arguments_valid(&self.command.options, &self.options)
			&& self.command.wire_bytes()
				+ self.options.iter().map(Argument::wire_bytes).sum::<usize>()
				+ 1024 <= MAX_SUBMISSION_BYTES
	}
	pub fn has_attachments(&self) -> bool {
		!self.attachment_indices().is_empty()
	}
	pub fn attachment_indices(&self) -> Vec<usize> {
		let mut out = Vec::new();
		for arg in &self.options {
			arg.collect_attachments(&mut out);
		}
		out
	}
}

pub fn catalog_bytes(commands: &[Command]) -> usize {
	let mut seen_permissions = BTreeSet::new();
	let mut total = 0usize;
	for command in commands {
		total = total.saturating_add(command.own_bytes());
		let ptr = Arc::as_ptr(&command.application_permissions) as usize;
		if seen_permissions.insert(ptr) {
			total = total.saturating_add(command.application_permissions.bytes());
		}
	}
	total
}
pub fn valid_catalog(commands: &[Command]) -> bool {
	let mut ids = BTreeSet::new();
	commands.len() <= MAX_COMMANDS
		&& commands
			.iter()
			.all(|command| command.valid() && ids.insert(command.id))
		&& catalog_bytes(commands) <= MAX_CATALOG_BYTES
}
pub fn valid_autocomplete_choices(choices: &[Choice]) -> bool {
	choices.len() <= MAX_AUTOCOMPLETE_CHOICES && choices.iter().all(Choice::valid)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn sample_command() -> Command {
		Command {
			id: Id(10),
			version: Id(11),
			application_id: Id(12),
			guild_id: None,
			kind: CHAT_INPUT,
			name: "sample".into(),
			name_default: None,
			description: "Line 1\nLine 2\tindented\r".into(),
			description_default: None,
			options: Vec::new(),
			contexts: Some(vec![0, 1, 2, 3]),
			integration_types: Some(vec![0, 1, 2]),
			raw: String::new(),
			application_name: "Sample".into(),
			application_icon: None,
			default_member_permissions: None,
			permissions: CommandPermissions::default(),
			application_permissions: Arc::new(CommandPermissions::default()),
			user_installed: false,
		}
	}

	#[test]
	fn relaxed_schema_tolerates_newlines_empty_desc_context_cmds_attachments_and_future_enums() {
		let mut cmd = sample_command();
		assert!(cmd.valid());

		cmd.description.clear();
		assert!(cmd.valid(), "empty descriptions are allowed");

		// 100 role overwrites plus current-user boolean must remain valid.
		let mut perms = CommandPermissions {
			user: Some(true),
			..Default::default()
		};
		for id in 1..=100 {
			perms.roles.insert(Id(id), true);
		}
		assert!(perms.valid());
		perms.roles.insert(Id(101), true);
		assert!(!perms.valid());

		// Context commands allow spaces and empty descriptions, but no options.
		let mut user_cmd = sample_command();
		user_cmd.kind = USER;
		user_cmd.name = "Inspect User Profile".into();
		user_cmd.description.clear();
		assert!(user_cmd.valid());

		let mut msg_cmd = sample_command();
		msg_cmd.kind = MESSAGE;
		msg_cmd.name = "Translate Message".into();
		msg_cmd.description.clear();
		assert!(msg_cmd.valid());

		// Empty SUB_COMMAND_GROUP is valid in schema, but cannot be invoked directly.
		cmd.options = vec![CommandOption {
			kind: 2,
			name: "empty_group".into(),
			description: "Empty group".into(),
			options: Vec::new(),
			..Default::default()
		}];
		assert!(cmd.valid());
		assert!(cmd.options_at(&["empty_group".into()]).is_err());

		// Empty or length-mismatched choice value on required string option is valid.
		cmd.options = vec![
			CommandOption {
				kind: 3,
				name: "mode".into(),
				description: "Mode".into(),
				required: true,
				min_length: Some(5),
				choices: vec![
					Choice {
						name: "Default".into(),
						value: Value::String(String::new()),
					},
					Choice {
						name: "Fast".into(),
						value: Value::String("ok".into()),
					},
				],
				..Default::default()
			},
			CommandOption {
				kind: 11,
				name: "file".into(),
				description: "Attachment".into(),
				..Default::default()
			},
		];
		assert!(cmd.valid());
		let inv = cmd
			.invocation(
				&[],
				&[("mode".into(), "ok".into()), ("file".into(), "0".into())],
			)
			.unwrap();
		assert!(inv.valid());
		assert!(inv.has_attachments());
		assert_eq!(inv.attachment_indices(), vec![0]);
		assert!(
			cmd.invocation(
				&[],
				&[("mode".into(), "ok".into()), ("file".into(), "10".into())]
			)
			.is_err()
		);
	}

	#[test]
	fn shared_application_permissions_arc_is_counted_once_in_catalog_bytes() {
		let mut perms = CommandPermissions::default();
		for id in 1..=100 {
			perms.roles.insert(Id(id), true);
		}
		let shared = Arc::new(perms);
		let commands: Vec<Command> = (1..=800)
			.map(|id| {
				let mut cmd = sample_command();
				cmd.id = Id(id);
				cmd.application_permissions = Arc::clone(&shared);
				cmd
			})
			.collect();
		assert!(valid_catalog(&commands));
		assert!(catalog_bytes(&commands) < MAX_CATALOG_BYTES);
	}

	#[test]
	fn autocomplete_options_uses_canonical_names_and_marks_focused() {
		let mut cmd = sample_command();
		cmd.name = "meteo".into();
		cmd.name_default = Some("weather".into());
		cmd.options = vec![CommandOption {
			kind: 3,
			name: "ville".into(),
			name_default: Some("city".into()),
			description: "City".into(),
			autocomplete: true,
			..Default::default()
		}];
		assert_eq!(cmd.canonical_name(), "weather");
		let args = cmd
			.autocomplete_options(&[], &[("ville".into(), "Par".into())], "ville")
			.unwrap();
		assert_eq!(args.len(), 1);
		assert_eq!(args[0].name, "city");
		assert!(args[0].focused);
		assert_eq!(args[0].value, Some(Value::String("Par".into())));
	}
}
