//! Images attached to an answer: pasted, picked or taken off again.
use super::*;
use monocode_core::session::composer::image_mime;

impl QuestionCard {
    /// Ctrl+V of an image or copied image files attaches them to the question
    /// shown. False when the clipboard holds neither, so text pastes as usual.
    pub(super) fn paste_images(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.request.items[self.step].allow_custom {
            return false;
        }
        let Some(clipboard) = cx.read_from_clipboard() else {
            return false;
        };
        let mut paths = Vec::new();
        let mut images = Vec::new();
        for entry in clipboard.entries() {
            match entry {
                gpui::ClipboardEntry::ExternalPaths(copied) => {
                    paths.extend(copied.paths().iter().cloned())
                }
                gpui::ClipboardEntry::Image(image) => images.push(image.clone()),
                _ => {}
            }
        }
        if paths.is_empty() && images.is_empty() {
            return false;
        }
        let dir = self.image_dir.clone();
        let work = cx.background_executor().spawn(async move {
            if !images.is_empty() {
                std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            }
            for image in images {
                let path = dir.join(format!(
                    "pasted-{}.{}",
                    monocode_core::mono::new_id(),
                    image.format().extension()
                ));
                std::fs::write(&path, image.bytes()).map_err(|e| e.to_string())?;
                paths.push(path);
            }
            Ok(paths)
        });
        let ix = self.step;
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| this.attach(ix, result, cx));
        })
        .detach();
        true
    }
    pub(super) fn choose_images(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach images".into()),
        });
        let ix = self.step;
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| this.attach(ix, Ok(paths), cx));
            }
        })
        .detach();
    }
    pub(super) fn attach(
        &mut self,
        ix: usize,
        paths: Result<Vec<PathBuf>, String>,
        cx: &mut Context<Self>,
    ) {
        self.keep_open(cx);
        self.image_error = match paths {
            Ok(paths) => {
                let (images, other): (Vec<_>, Vec<_>) =
                    paths.into_iter().partition(|p| image_mime(p).is_some());
                for path in images {
                    if !self.images[ix].contains(&path) {
                        self.images[ix].push(path);
                    }
                }
                (!other.is_empty())
                    .then(|| "Only PNG, JPEG, GIF and WebP images can be attached.".to_owned())
            }
            Err(error) => Some(format!("Couldn't attach the image: {error}")),
        };
        cx.notify();
    }
    pub(super) fn remove_image(&mut self, ix: usize, at: usize, cx: &mut Context<Self>) {
        if at < self.images[ix].len() {
            self.images[ix].remove(at);
            cx.notify();
        }
    }
    /// The question's attached images, each with a way to take it off, and
    /// why the last attach failed.
    pub(super) fn image_chips(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ix = self.step;
        if self.images[ix].is_empty() && self.image_error.is_none() {
            return None;
        }
        let chips = self.images[ix].iter().enumerate().map(|(at, path)| {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            div()
                .id(("question-image", at))
                .h(px(22.))
                .pl(px(8.))
                .pr(px(2.))
                .rounded(px(6.))
                .bg(content(0.07))
                .flex()
                .items_center()
                .gap(px(4.))
                .text_color(content(0.75))
                .child(div().max_w(px(200.)).truncate().child(name))
                .child(
                    div()
                        .id(("question-image-remove", at))
                        .role(Role::Button)
                        .aria_label("Remove image")
                        .cursor_pointer()
                        .p(px(3.))
                        .rounded(px(4.))
                        .hover(|s| s.bg(content(0.1)))
                        .child(icon("close", 10.).text_color(content(0.6)))
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_image(ix, at, cx))),
                )
        });
        Some(
            div()
                .mx(px(10.))
                .mt(px(4.))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .text_size(px(11.))
                .children(chips)
                .children(
                    self.image_error
                        .clone()
                        .map(|error| div().text_color(gpui::rgb(0xf87171)).child(error)),
                )
                .into_any_element(),
        )
    }
}
