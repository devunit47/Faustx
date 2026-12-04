use std::path::Path;

use faustx_data::Locale;
use faustx_win32::{AlertSound, AlertSoundError, validate_alert_sound};
use gpui_kit::{
    AppContext, Context, Div, Entity, ParentElement, Styled, Subscription, Window,
    base::Disableable,
    component::{
        Sizable,
        button::Button,
        slider::{Slider, SliderEvent, SliderState},
    },
    div, px,
};

use super::{Model, Overlay, setting_group, setting_hint, setting_row, tr};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Picking,
    Previewing,
    PickerError,
    SoundError(AlertSoundError),
}

impl Status {
    fn busy(self) -> bool {
        matches!(self, Self::Picking | Self::Previewing)
    }

    fn text(self, locale: Locale) -> &'static str {
        match self {
            Self::Picking => tr(
                locale,
                "音声ファイルを選択・確認中…",
                "Selecting and checking audio…",
            ),
            Self::Previewing => tr(locale, "試聴中…", "Previewing…"),
            Self::PickerError => tr(
                locale,
                "ファイル選択画面を開けませんでした。",
                "The file picker could not be opened.",
            ),
            Self::SoundError(error) => match error {
                AlertSoundError::MissingFile => tr(
                    locale,
                    "音声ファイルが見つかりません。選び直してください。",
                    "The audio file is missing. Choose it again.",
                ),
                AlertSoundError::UnreadableFile => tr(
                    locale,
                    "音声ファイルを読み取れません。",
                    "The audio file could not be read.",
                ),
                AlertSoundError::FileTooLarge => tr(
                    locale,
                    "音声ファイルが大きすぎます（上限 128 MB）。",
                    "The audio file exceeds the 128 MiB limit.",
                ),
                AlertSoundError::Decode => tr(
                    locale,
                    "音声をデコードできません。別のファイルを選んでください。",
                    "This audio could not be decoded. Choose another file.",
                ),
                AlertSoundError::Playback => tr(
                    locale,
                    "音声を再生できません。出力デバイスを確認してください。",
                    "Audio playback failed. Check your output device.",
                ),
            },
        }
    }
}

pub(in crate::overlay) struct SoundControls {
    volume: Entity<SliderState>,
    statuses: [Option<Status>; AlertSound::ALL.len()],
}

impl SoundControls {
    pub(in crate::overlay) fn new(volume: u8, cx: &mut Context<Overlay>) -> (Self, Subscription) {
        let slider = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .step(1.)
                .default_value(f32::from(volume))
        });
        let subscription = cx.subscribe(&slider, |overlay, _, event, cx| match event {
            SliderEvent::Change(value) => {
                // The slider emits only snapped integer values from 0 to 100.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let volume = value.end().round() as u8;
                overlay
                    .model
                    .update(cx, |model, _| model.set_alert_sound_volume(volume));
                cx.notify();
            }
            SliderEvent::Release(_) => overlay.update_model(cx, |_| {}),
        });
        (
            Self {
                volume: slider,
                statuses: Default::default(),
            },
            subscription,
        )
    }

    pub(super) fn render(
        &self,
        model: &Model,
        native_available: bool,
        cx: &Context<Overlay>,
    ) -> Div {
        let locale = model.locale;
        let volume = model.settings.alert_sound_volume;
        let label = tr(locale, "通知音量", "Notification volume");
        let value = if volume == 0 {
            tr(locale, "ミュート", "Muted").to_owned()
        } else {
            format!("{volume}%")
        };
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(setting_row(
                label,
                Some(setting_hint(cx, value)),
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("alert-volume-down")
                            .small()
                            .label(tr(locale, "−", "−"))
                            .disabled(volume == 0)
                            .on_click(cx.listener(|overlay, _, window, cx| {
                                overlay.step_alert_volume(false, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .w(px(180.))
                            .child(Slider::new(&self.volume).accessibility_label(label)),
                    )
                    .child(
                        Button::new("alert-volume-up")
                            .small()
                            .label(tr(locale, "+", "+"))
                            .disabled(volume == 100)
                            .on_click(cx.listener(|overlay, _, window, cx| {
                                overlay.step_alert_volume(true, window, cx);
                            })),
                    ),
            ))
            .child(
                setting_group(tr(locale, "通知音の割り当て", "Sounds by event")).children(
                    AlertSound::ALL.map(|sound| self.sound_row(sound, model, native_available, cx)),
                ),
            )
    }

    fn sound_row(
        &self,
        sound: AlertSound,
        model: &Model,
        native_available: bool,
        cx: &Context<Overlay>,
    ) -> Div {
        let locale = model.locale;
        let index = sound.index();
        let status = self.statuses[index];
        let busy = status.is_some_and(Status::busy);
        let picker_open = self.statuses.contains(&Some(Status::Picking));
        let name = match sound {
            AlertSound::LiveListing => tr(
                locale,
                "定期巡回（疑似ライブ）の新着",
                "Periodic search: new listing",
            ),
            AlertSound::LiveTargetHit => tr(
                locale,
                "定期巡回（疑似ライブ）の目標価格以下",
                "Periodic search: price target hit",
            ),
            AlertSound::Whisper => tr(locale, "ウィスパー", "Whisper"),
        };
        let path = model.settings.alert_sounds.get(sound);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(setting_row(
                name,
                Some(
                    setting_hint(
                        cx,
                        path.unwrap_or(tr(locale, "内蔵チャイム", "Built-in chime"))
                            .to_owned(),
                    )
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle(),
                ),
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new(("choose-alert-sound", index))
                            .small()
                            .label(tr(locale, "ファイルを選ぶ", "Choose file"))
                            .disabled(!native_available || busy || picker_open)
                            .on_click(cx.listener(move |overlay, _, _, cx| {
                                overlay.pick_alert_sound(sound, cx);
                            })),
                    )
                    .child(
                        Button::new(("reset-alert-sound", index))
                            .small()
                            .label(tr(locale, "既定に戻す", "Restore default"))
                            .disabled(path.is_none() || busy)
                            .on_click(cx.listener(move |overlay, _, _, cx| {
                                overlay.set_sound_status(sound, None, cx);
                                overlay
                                    .update_model(cx, |model| model.set_alert_sound(sound, None));
                            })),
                    )
                    .child(
                        Button::new(("preview-alert-sound", index))
                            .small()
                            .label(tr(locale, "試聴", "Preview"))
                            .disabled(busy)
                            .on_click(cx.listener(move |overlay, _, _, cx| {
                                overlay.preview_alert_sound(sound, cx);
                            })),
                    ),
            ))
            .children(status.map(|status| setting_hint(cx, status.text(locale))))
    }
}

impl Overlay {
    fn step_alert_volume(&self, increase: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(controls) = &self.sound_controls else {
            return;
        };
        let volume = self.model.read(cx).settings.alert_sound_volume;
        let volume = if increase {
            volume.saturating_add(1).min(100)
        } else {
            volume.saturating_sub(1)
        };
        controls.volume.update(cx, |slider, cx| {
            slider.set_value(f32::from(volume), window, cx);
        });
        self.update_model(cx, |model| model.set_alert_sound_volume(volume));
    }

    fn set_sound_status(
        &mut self,
        sound: AlertSound,
        status: Option<Status>,
        cx: &mut Context<Self>,
    ) {
        if let Some(controls) = &mut self.sound_controls {
            controls.statuses[sound.index()] = status;
            cx.notify();
        }
    }

    fn pick_alert_sound(&mut self, sound: AlertSound, cx: &mut Context<Self>) {
        let Some(native) = self.native else { return };
        let locale = self.model.read(cx).locale;
        let Ok(selection) = native.pick_alert_sound(
            tr(locale, "通知音を選択", "Choose a notification sound"),
            tr(locale, "音声ファイル", "Audio files"),
            tr(locale, "すべてのファイル", "All files"),
        ) else {
            self.set_sound_status(sound, Some(Status::PickerError), cx);
            return;
        };
        self.set_sound_status(sound, Some(Status::Picking), cx);
        cx.spawn(async move |overlay, cx| {
            let selection = match selection.await {
                Ok(Ok(Some(path))) => {
                    cx.background_executor()
                        .spawn(async move {
                            validate_alert_sound(Path::new(&path))
                                .map(|()| Some(path))
                                .map_err(Status::SoundError)
                        })
                        .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(Status::PickerError),
            };
            drop(overlay.update(cx, |overlay, cx| match selection {
                Ok(path) => {
                    overlay.set_sound_status(sound, None, cx);
                    if let Some(path) = path {
                        overlay.update_model(cx, |model| model.set_alert_sound(sound, Some(&path)));
                    }
                }
                Err(status) => overlay.set_sound_status(sound, Some(status), cx),
            }));
        })
        .detach();
    }

    fn preview_alert_sound(&mut self, sound: AlertSound, cx: &mut Context<Self>) {
        let result = self.model.read(cx).preview_alert_sound(sound);
        self.set_sound_status(sound, Some(Status::Previewing), cx);
        cx.spawn(async move |overlay, cx| {
            let status = result
                .await
                .ok()
                .and_then(Result::err)
                .map(Status::SoundError);
            drop(overlay.update(cx, |overlay, cx| {
                overlay.set_sound_status(sound, status, cx);
            }));
        })
        .detach();
    }
}
