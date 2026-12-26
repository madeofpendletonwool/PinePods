//! The server's AI: on or off, where transcription and ad detection run, and whether
//! every podcast gets them.

use gpui_kit::component::button::Button;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::admin::{AiFeatures, AiKeys, AiModels, AiSetup, ModelPull};

use super::{failed, group, load, note, notify_done, notify_error, row, send, spinner};
use crate::i18n::t;
use crate::ui::Loadable;
use crate::ui::form::{self, Field};
use crate::ui::podcast_settings::choice;
use crate::ui::request::{ask, http};

#[derive(Clone)]
struct State {
    features: AiFeatures,
    setup: AiSetup,
    models: AiModels,
}

pub struct AiSection {
    state: Loadable<State>,
    _load: Task<()>,
}

/// How ads can be looked for, as the server names them.
const AD_BACKENDS: [(&str, &str); 3] = [
    ("local", "ai.on_container"),
    ("remote", "ai.on_openai"),
    ("anthropic", "ai.on_anthropic"),
];

impl AiSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            state: Loadable::Loading,
            _load: Task::ready(()),
        };
        section.load(cx);
        section
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let http = http(cx);
        self._load = load(
            cx,
            async move {
                Ok(State {
                    features: http.ai_features().await?,
                    setup: http.ai_setup().await?,
                    // Only a connected container has any.
                    models: http.ai_models().await.unwrap_or_default(),
                })
            },
            |section: &mut Self, result, _| {
                section.state = match result {
                    Ok(state) => Loadable::Ready(state),
                    Err(e) => Loadable::Failed(e),
                };
            },
        );
    }

    fn done(
        &mut self,
        result: Result<(), SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = result {
            notify_error(e, window, cx);
        }
        crate::ui::episode_edit::refresh_ai(cx);
        self.load(cx);
    }

    fn turn(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.set_ai_enabled(on).await },
            Self::done,
        );
    }

    fn set_defaults(&mut self, features: AiFeatures, window: &mut Window, cx: &mut Context<Self>) {
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.set_ai_defaults(&features).await },
            Self::done,
        );
    }

    fn save(&mut self, setup: AiSetup, keys: AiKeys, window: &mut Window, cx: &mut Context<Self>) {
        let http = http(cx);
        send(
            window,
            cx,
            async move { http.set_ai_setup(&setup, &keys).await },
            Self::done,
        );
    }

    fn transcription_server(&self, setup: &AiSetup, window: &mut Window, cx: &mut Context<Self>) {
        let fields = vec![
            Field::new(t(cx, "ai.address"), &setup.transcription_url)
                .help(t(cx, "ai.transcription_address_help")),
            Field::new(t(cx, "ai.model"), &setup.transcription_remote_model),
            Field::new(t(cx, "ai.language"), &setup.transcription_language)
                .help(t(cx, "ai.language_help")),
            key_field(setup.has_transcription_api_key, cx),
        ];
        let (setup, page) = (setup.clone(), cx.entity().downgrade());
        form::open(
            t(cx, "ai.transcription_server"),
            None,
            fields,
            None,
            window,
            cx,
            move |mut values, window, cx| {
                let key = values.pop().filter(|key| !key.is_empty());
                let setup = AiSetup {
                    transcription_backend: "openai".into(),
                    transcription_url: values[0].clone(),
                    transcription_remote_model: values[1].clone(),
                    transcription_language: values[2].clone(),
                    ..setup.clone()
                };
                let keys = AiKeys {
                    transcription: key,
                    llm: None,
                };
                page.update(cx, |section, cx| section.save(setup, keys, window, cx))
                    .ok();
            },
        );
    }

    fn ad_server(
        &self,
        setup: &AiSetup,
        backend: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fields = vec![
            Field::new(t(cx, "ai.address"), &setup.llm_url),
            Field::new(t(cx, "ai.model"), &setup.llm_model),
            key_field(setup.has_api_key, cx),
        ];
        let (setup, page) = (setup.clone(), cx.entity().downgrade());
        form::open(
            t(cx, "ai.ad_server"),
            None,
            fields,
            None,
            window,
            cx,
            move |mut values, window, cx| {
                let key = values.pop().filter(|key| !key.is_empty());
                let setup = AiSetup {
                    llm_backend: backend.into(),
                    llm_url: values[0].clone(),
                    llm_model: values[1].clone(),
                    ..setup.clone()
                };
                let keys = AiKeys {
                    llm: key,
                    transcription: None,
                };
                page.update(cx, |section, cx| section.save(setup, keys, window, cx))
                    .ok();
            },
        );
    }

    /// A drop-down of the container's models.
    fn model_choice(
        &self,
        id: &'static str,
        models: &[String],
        current: &str,
        set: fn(&mut AiSetup, String),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut names = models.to_vec();
        if !names.iter().any(|name| name == current) {
            names.insert(0, current.to_string());
        }
        let choices = names
            .iter()
            .map(|name| {
                let label = if name.is_empty() {
                    t(cx, "ai.no_model")
                } else {
                    name.clone().into()
                };
                (label, name == current)
            })
            .collect();
        let page = cx.entity().downgrade();
        choice(id, choices, move |i, window, cx| {
            let name = names[i].clone();
            page.update(cx, |section, cx| {
                if let Loadable::Ready(state) = &section.state {
                    let mut setup = state.setup.clone();
                    set(&mut setup, name);
                    section.save(setup, AiKeys::default(), window, cx)
                }
            })
            .ok();
        })
        .into_any_element()
    }
}

fn key_field(stored: bool, cx: &App) -> Field {
    let field = Field::new(t(cx, "ai.key"), "").secret();
    if stored {
        field.help(t(cx, "ai.key_kept"))
    } else {
        field.help(t(cx, "ai.key_optional"))
    }
}

fn pull_model(window: &mut Window, cx: &mut App) {
    let fields = vec![
        Field::new(t(cx, "ai.whisper_name"), "").help(t(cx, "ai.whisper_help")),
        Field::new(t(cx, "ai.repo"), "").help(t(cx, "ai.repo_help")),
        Field::new(t(cx, "ai.file"), ""),
    ];
    form::open(
        t(cx, "ai.pull"),
        Some(t(cx, "ai.pull_body")),
        fields,
        None,
        window,
        cx,
        |values, window, cx| {
            let Some(pull) = pull_from(values) else {
                return;
            };
            let http = http(cx);
            ask(
                window,
                cx,
                async move { http.pull_model(&pull).await },
                |(), window, cx| notify_done("ai.pull_started", window, cx),
            );
        },
    );
}

/// A speech model by name, or else a language model's file.
fn pull_from(values: Vec<String>) -> Option<ModelPull> {
    let [whisper, repo, filename] = values.try_into().ok()?;
    if !whisper.is_empty() {
        return Some(ModelPull {
            kind: "whisper".into(),
            model: whisper,
            ..Default::default()
        });
    }
    (!repo.is_empty() && !filename.is_empty()).then(|| ModelPull {
        kind: "gguf".into(),
        model: filename.clone(),
        repo,
        filename,
    })
}

impl Render for AiSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let State {
            features,
            setup,
            models,
        } = match &self.state {
            Loadable::Loading => return spinner(cx),
            Loadable::Failed(e) => return failed(e, cx),
            Loadable::Ready(state) => state.clone(),
        };
        let page = cx.entity().downgrade();
        let status = if features.connected {
            "ai.connected"
        } else {
            "ai.not_connected"
        };
        let switch = v_flex()
            .gap_3()
            .pt_4()
            .child(note(t(cx, "ai.body"), cx))
            .child(row(
                t(cx, "ai.enable"),
                Some(t(cx, status)),
                Switch::new("ai-enabled")
                    .checked(features.enabled)
                    .on_click(
                        cx.listener(|section, on: &bool, window, cx| section.turn(*on, window, cx)),
                    ),
                cx,
            ));
        if !features.enabled {
            return v_flex().child(switch).into_any_element();
        }

        let remote = setup.transcription_backend == "openai";
        let where_choices = vec![
            (t(cx, "ai.on_container"), !remote),
            (t(cx, "ai.on_openai"), remote),
        ];
        let (picked, on_page) = (setup.clone(), page.clone());
        let transcription = group(t(cx, "ai.transcription"), cx)
            .child(row(
                t(cx, "ai.where"),
                None,
                choice("ai-transcription", where_choices, move |i, window, cx| {
                    on_page
                        .update(cx, |section, cx| {
                            if i == 1 {
                                return section.transcription_server(&picked, window, cx);
                            }
                            let setup = AiSetup {
                                transcription_backend: "sidecar".into(),
                                ..picked.clone()
                            };
                            section.save(setup, AiKeys::default(), window, cx)
                        })
                        .ok();
                }),
                cx,
            ))
            .child(if remote {
                let current = setup.clone();
                row(
                    t(cx, "ai.transcription_server"),
                    Some(setup.transcription_url.clone().into()),
                    Button::new("edit-transcription")
                        .label(t(cx, "ai.change"))
                        .small()
                        .outline()
                        .on_click(cx.listener(move |section, _, window, cx| {
                            section.transcription_server(&current, window, cx)
                        })),
                    cx,
                )
            } else {
                row(
                    t(cx, "ai.model"),
                    Some(t(cx, "ai.whisper_model_body")),
                    self.model_choice(
                        "ai-whisper",
                        &models.whisper,
                        &setup.transcription_model,
                        |setup, name| setup.transcription_model = name,
                        cx,
                    ),
                    cx,
                )
            });

        let ad_choices = AD_BACKENDS
            .iter()
            .map(|(id, key)| (t(cx, key), setup.llm_backend == *id))
            .collect();
        let picked = setup.clone();
        let ads = group(t(cx, "ai.ads"), cx)
            .child(note(t(cx, "ai.ads_body"), cx))
            .child(row(
                t(cx, "ai.where"),
                None,
                choice("ai-ads", ad_choices, move |i, window, cx| {
                    page.update(cx, |section, cx| {
                        if i > 0 {
                            return section.ad_server(&picked, AD_BACKENDS[i].0, window, cx);
                        }
                        // A remote model's name means nothing to the container.
                        let setup = AiSetup {
                            llm_backend: "local".into(),
                            llm_model: String::new(),
                            ..picked.clone()
                        };
                        section.save(setup, AiKeys::default(), window, cx)
                    })
                    .ok();
                }),
                cx,
            ))
            .child(if setup.llm_backend == "local" {
                row(
                    t(cx, "ai.model"),
                    None,
                    self.model_choice(
                        "ai-llm",
                        &models.llm_local,
                        &setup.llm_model,
                        |setup, name| setup.llm_model = name,
                        cx,
                    ),
                    cx,
                )
            } else {
                let current = setup.clone();
                let backend = AD_BACKENDS
                    .iter()
                    .map(|(id, _)| *id)
                    .find(|id| *id == setup.llm_backend)
                    .unwrap_or("remote");
                row(
                    t(cx, "ai.ad_server"),
                    Some(format!("{} · {}", setup.llm_url, setup.llm_model).into()),
                    Button::new("edit-ads")
                        .label(t(cx, "ai.change"))
                        .small()
                        .outline()
                        .on_click(cx.listener(move |section, _, window, cx| {
                            section.ad_server(&current, backend, window, cx)
                        })),
                    cx,
                )
            })
            .when(features.connected, |col| {
                col.child(row(
                    t(cx, "ai.pull"),
                    Some(t(cx, "ai.pull_row_body")),
                    Button::new("pull-model")
                        .label(t(cx, "ai.pull_button"))
                        .small()
                        .outline()
                        .on_click(|_, window, cx| pull_model(window, cx)),
                    cx,
                ))
            });

        let default =
            |id: &'static str, on: bool, set: fn(&mut AiFeatures, bool), cx: &mut Context<Self>| {
                Switch::new(id).checked(on).on_click(cx.listener(
                    move |section, on: &bool, window, cx| {
                        let mut features = features;
                        set(&mut features, *on);
                        section.set_defaults(features, window, cx)
                    },
                ))
            };
        let every = group(t(cx, "ai.every_podcast"), cx)
            .child(row(
                t(cx, "ai.transcribe_all"),
                Some(t(cx, "ai.transcribe_all_body")),
                default(
                    "ai-transcribe-all",
                    features.auto_transcribe_all,
                    |f, on| f.auto_transcribe_all = on,
                    cx,
                ),
                cx,
            ))
            .child(row(
                t(cx, "ai.ads_all"),
                Some(t(cx, "ai.ads_all_body")),
                default(
                    "ai-ads-all",
                    features.auto_detect_ads_all,
                    |f, on| f.auto_detect_ads_all = on,
                    cx,
                ),
                cx,
            ))
            .child(row(
                t(cx, "ai.queued_only"),
                Some(t(cx, "ai.queued_only_body")),
                default(
                    "ai-queued-only",
                    features.auto_queued_only,
                    |f, on| f.auto_queued_only = on,
                    cx,
                ),
                cx,
            ));
        v_flex()
            .child(switch)
            .child(transcription)
            .child(ads)
            .child(every)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::pull_from;

    #[test]
    fn a_pull_is_a_speech_model_or_a_whole_file() {
        let values = |a: &str, b: &str, c: &str| vec![a.into(), b.into(), c.into()];
        assert_eq!(pull_from(values("small", "", "")).unwrap().kind, "whisper");
        let gguf = pull_from(values("", "org/model", "model.gguf")).unwrap();
        assert_eq!(
            (gguf.kind.as_str(), gguf.repo.as_str()),
            ("gguf", "org/model")
        );
        assert_eq!(pull_from(values("", "org/model", "")), None);
    }
}
