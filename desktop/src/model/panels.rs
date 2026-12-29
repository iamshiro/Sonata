use super::*;
type Options = Vec<(String, V)>;
fn row(name: &str, value: &str, a: Act) -> Row {
    Row(name.into(), value.into(), a, FG)
}
fn group(s: &str) -> Row {
    Row(s.into(), String::new(), Nop, ORANGE)
}
fn switch(name: &str, state: bool, a: Act) -> Row {
    Row(
        name.into(),
        on(state).into(),
        a,
        if state { MINT } else { DIM },
    )
}
fn confirm(msg: &str, action: Act) -> Act {
    Confirm(msg.into(), Box::new(action))
}
fn option(name: &str, v: &V, key: &str, items: Options) -> Row {
    let label = items
        .iter()
        .find(|(_, id)| id == v)
        .map(|p| p.0.clone())
        .unwrap_or_else(|| "Выбрать".into());
    row(name, &format!("{label}    ›"), Choose(key.into(), items))
}
impl Ui {
    fn devices(&self, kind: &str) -> Options {
        let mut opts = vec![("Не назначено".into(), json!(""))];
        for d in list(&self.sources["devices"]) {
            if txt(&d["kind"]) == kind {
                opts.push((txt(&d["name"]).into(), d["id"].clone()))
            }
        }
        opts
    }
    fn opts(&self, p: &str, name: &str, values: Options) -> Row {
        option(name, self.cfg.pointer(p).unwrap_or(&V::Null), p, values)
    }
    fn boolean(&self, p: &str, label: &str) -> Row {
        let val = self.cfg.pointer(p).is_some_and(flag);
        switch(label, val, Set(p.into(), json!(!val)))
    }
    fn app_list(&self) -> Vec<(String, String, Option<usize>)> {
        let mut out = vec![];
        for a in list(&self.sources["apps"]) {
            let exe = txt(&a["exe"]);
            let label = format!(
                "{}{}   ·   {}",
                if flag(&a["active"]) { "●  " } else { "" },
                txt(&a["display_name"]),
                exe
            );
            out.push((exe.to_string(), label, None))
        }
        for i in 1..=self.count() {
            for app in list(&strip(&self.cfg, i)["apps"]) {
                let exe = txt(app);
                if let Some(item) = out.iter_mut().find(|a| a.0 == exe) {
                    item.2 = Some(i - 1)
                } else {
                    out.push((exe.into(), exe.into(), Some(i - 1)))
                }
            }
        }
        out
    }
    pub(super) fn app_choice(&self, exe: &str) -> Act {
        let mut opts = vec![("Снять назначение".into(), V::Null)];
        for i in 1..=self.count() {
            opts.push((txt(&strip(&self.cfg, i)["name"]).into(), json!(i - 1)))
        }
        Choose(format!("@app:{exe}"), opts)
    }
    fn routes(&self, rows: &mut Vec<Row>) {
        let source = self.page == Page::Sources;
        let i = self.selected;
        let p = path(i);
        let obj = strip(&self.cfg, i);
        if source {
            rows.push(row(
                "Название",
                txt(&obj["name"]),
                Edit(format!("{p}/name")),
            ));
            rows.push(self.boolean(
                &format!("{p}/system_catchall"),
                "Все неназначенные приложения",
            ));
            rows.push(self.opts(
                &format!("{p}/virtual_cable_id"),
                "Виртуальный кабель",
                self.devices("output"),
            ));
            rows.push(row(
                "Убрать все источники",
                "Очистить",
                confirm("Очистить источники канала?", Command("clear")),
            ));
            if self.count() > 1 {
                rows.push(row(
                    "Удалить полосу",
                    "Удалить",
                    confirm("Удалить канал и сдвинуть остальные полосы?", Remove(i)),
                ))
            }
        }
        rows.push(row("Обновить список", "Обновить", Command("scan")));
        rows.push(row(
            "Указать процесс вручную",
            "+  .exe",
            Edit("@app".into()),
        ));
        rows.push(group("Приложения"));
        for (exe, label, assigned) in self.app_list() {
            if source {
                let active = assigned == i.checked_sub(1);
                rows.push(switch(
                    &label,
                    active,
                    Assign(exe, if active { None } else { i.checked_sub(1) }),
                ))
            } else {
                let name = assigned
                    .map(|n| txt(&strip(&self.cfg, n + 1)["name"]))
                    .unwrap_or("Не назначено");
                rows.push(row(&label, name, self.app_choice(&exe)))
            }
        }
        if source {
            rows.push(group("Устройства захвата и воспроизведения"));
            let mut devices = list(&self.sources["devices"]).to_vec();
            for d in list(&obj["devices"]) {
                if !devices.iter().any(|e| e["id"] == d["id"]) {
                    devices.push(d.clone())
                }
            }
            for d in devices {
                let label = format!(
                    "{}   /   {}",
                    if d["kind"] == "input" {
                        "Вход"
                    } else {
                        "Выход"
                    },
                    txt(&d["name"])
                );
                let active = list(&obj["devices"]).iter().any(|e| e["id"] == d["id"]);
                rows.push(switch(&label, active, Device(d)))
            }
        }
    }
    fn audio(&self, r: &mut Vec<Row>) {
        let a = &self.levels.asio;
        let modes = || {
            vec![
                ("ASIO".into(), json!("asio")),
                ("WASAPI".into(), json!("wasapi")),
            ]
        };
        r.push(group("Микрофон"));
        r.push(row(
            "Название",
            txt(&self.cfg["mic"]["name"]),
            Edit("/mic/name".into()),
        ));
        r.push(self.opts("/mic/source_mode", "Источник", modes()));
        r.push(self.opts(
            "/mic/wasapi_device_id",
            "Вход WASAPI",
            self.devices("input"),
        ));
        r.push(self.boolean("/mic/direct_monitor", "Прямой мониторинг"));
        r.push(self.boolean("/mic/monitor_fx", "Слышать обработанный сигнал"));
        r.push(group("ASIO"));
        let drivers = list(&self.drivers)
            .iter()
            .map(|d| (txt(&d["name"]).to_string(), d["name"].clone()))
            .collect();
        r.push(self.opts("/mic/asio/driver", "Драйвер", drivers));
        if let Some(e) = &a.error {
            r.push(Row(e.clone(), "".into(), Nop, RED))
        }
        r.push(row(
            "Панель драйвера",
            &format!(
                "{} сэмплов   ·   {:.1} мс   ›",
                a.buffer_size, a.roundtrip_ms
            ),
            Command("asio"),
        ));
        for (key, label) in [
            ("in_left", "Вход L"),
            ("in_right", "Вход R"),
            ("out_left", "Выход L"),
            ("out_right", "Выход R"),
        ] {
            let names = if key.starts_with("in") {
                &a.input_channels
            } else {
                &a.output_channels
            };
            let mut opts: Options = names
                .iter()
                .enumerate()
                .map(|(i, n)| (format!("{}   ·   {n}", i + 1), json!(i)))
                .collect();
            if opts.is_empty() {
                opts = (0..16).map(|i| (format!("{}", i + 1), json!(i))).collect()
            }
            if key == "in_right" {
                opts.insert(0, ("Моно".into(), json!(-1)))
            }
            r.push(self.opts(&format!("/mic/asio/{key}"), label, opts))
        }
        r.push(self.boolean("/mic/asio/use_output", "Выводить монитор через ASIO"));
        r.push(group("Маршрутизация"));
        r.push(self.opts("/master/personal_output_mode", "Монитор", modes()));
        for (k, l) in [
            ("personal_wasapi_a", "Monitor A"),
            ("personal_wasapi_b", "Monitor B"),
            ("stream_output_device", "Stream"),
            ("music_output_device", "Music"),
            ("mic_fx_output_device", "Mic FX"),
            ("system_loopback_device", "Системный звук"),
        ] {
            r.push(self.opts(&format!("/master/{k}"), l, self.devices("output")))
        }
        r.push(self.boolean("/master/mic_fx_enabled", "Выход Mic FX"));
        r.push(self.boolean("/master/mic_fx_pre_fader", "Mic FX до фейдера"));
        for (k, v) in &self.levels.outputs {
            if let Some(msg) = v {
                r.push(Row(format!("{k}   ·   {msg}"), "".into(), Nop, RED))
            }
        }
        r.push(group("Виртуальные кабели"));
        r.push(row(
            "VB-CABLE · сайт производителя",
            "Открыть",
            confirm("Открыть vb-audio.com в браузере?", Command("signed")),
        ));
    }
    fn midi_rows(&self, r: &mut Vec<Row>) {
        let mut opts = vec![("Автоматически".into(), json!(""))];
        opts.extend(
            list(&self.ports)
                .iter()
                .map(|v| (txt(v).to_string(), v.clone())),
        );
        r.push(self.opts("/port", "MIDI-вход", opts));
        r.push(row(
            "Выберите кнопку или фейдер, затем подвигайте регулятор",
            "MIDI Learn",
            Learn,
        ));
        for (k, l, b) in [
            ("series", "Обучать весь ряд", self.series),
            ("relative", "Относительные CC ±", self.relative),
            ("momentary", "Кнопки CC без фиксации", self.momentary),
        ] {
            r.push(switch(l, b, Toggle(k)))
        }
        r.push(group("Назначения"));
        r.push(row(
            "Сбросить пользовательские назначения",
            "Сбросить",
            confirm("Удалить все ваши MIDI-привязки?", Reset),
        ));
        if let Some(map) = self.cfg["bindings"].as_object() {
            for (k, v) in map {
                let target = super::control::binding_slot(txt(&v["slot"]))
                    .map(|(i, t)| {
                        format!(
                            "{}   ·   {}",
                            txt(&strip(&self.cfg, i)["name"]),
                            [
                                "Live",
                                "Monitor",
                                "Mute",
                                "Solo",
                                "Mute Live",
                                "Mute Monitor",
                                "Music"
                            ][t]
                        )
                    })
                    .unwrap_or_default();
                r.push(row(
                    &format!("{k}    →    {target}"),
                    "Отвязать",
                    Unbind(k.clone()),
                ))
            }
        }
    }
    fn echo_rows(&self, r: &mut Vec<Row>) {
        let e = self.echo.lock().unwrap().clone();
        let opts = self.echo_info["devices"]
            .as_object()
            .map(|o| o.iter().map(|(id, n)| (txt(n).into(), json!(id))).collect())
            .unwrap_or_default();
        r.push(option(
            "Физический выход",
            &json!(e.target),
            "@target",
            opts,
        ));
        r.push(switch("Защита от эха", e.enabled, Toggle("echo")));
        r.push(switch("Строгий режим", e.strict, Toggle("strict")));
        r.push(row("Добавить процесс", "+  .exe", Edit("@echo".into())));
        for item in list(&self.echo_info["rows"]) {
            r.push(row(
                txt(&item["app"]),
                if flag(&item["muted"]) {
                    "Mute"
                } else {
                    "Активно"
                },
                Nop,
            ))
        }
        if let Some(err) = self.echo_info["error"].as_str() {
            r.push(Row(err.into(), "".into(), Nop, RED))
        }
        r.push(group("Защищённые приложения"));
        let mut apps = e.apps.clone();
        for (exe, _, _) in self.app_list() {
            if !apps.contains(&exe) {
                apps.push(exe)
            }
        }
        for app in apps {
            r.push(switch(&app, e.apps.contains(&app), EchoApp(app.clone())))
        }
    }
    fn dsp_rows(&self, r: &mut Vec<Row>) {
        let p = format!("{}/dsp", path(self.selected));
        r.push(row("Цепочка плагинов", "VST3   ›", Go(Page::Plugins)));
        r.push(self.boolean(&format!("{p}/bypass_all"), "Обход обработки"));
        r.push(self.boolean(&format!("{p}/mono"), "Моно"));
        r.push(self.boolean(&format!("{p}/phase_invert"), "Инверсия фазы"));
        for (k, l, min, max, inc) in [
            ("gain_db", "Усиление, дБ", -24., 36., 0.5),
            ("hpf_enabled", "Фильтр низких частот", 0., 0., 0.),
            ("hpf_freq", "Срез, Гц", 20., 260., 1.),
            ("gate_enabled", "Гейт", 0., 0., 0.),
            ("gate_threshold_db", "Порог, дБ", -75., -5., 1.),
            ("gate_range_db", "Подавление, дБ", -80., 0., 1.),
            ("gate_attack_ms", "Атака, мс", 0.1, 50., 0.1),
            ("gate_hold_ms", "Удержание, мс", 0., 400., 5.),
            ("gate_release_ms", "Спад, мс", 10., 600., 5.),
            ("eq_enabled", "Эквалайзер", 0., 0., 0.),
            ("eq_low_freq", "Низкие, Гц", 40., 260., 1.),
            ("eq_low_db", "Низкие, дБ", -15., 15., 0.5),
            ("eq_mid_freq", "Средние, Гц", 250., 5500., 10.),
            ("eq_mid_q", "Добротность", 0.2, 6., 0.1),
            ("eq_mid_db", "Средние, дБ", -15., 15., 0.5),
            ("eq_high_freq", "Высокие, Гц", 3000., 18000., 50.),
            ("eq_high_db", "Высокие, дБ", -15., 15., 0.5),
            ("comp_enabled", "Компрессор", 0., 0., 0.),
            ("comp_threshold_db", "Порог, дБ", -60., 0., 0.5),
            ("comp_ratio", "Отношение", 1., 20., 0.1),
            ("comp_attack_ms", "Атака, мс", 0.1, 100., 0.1),
            ("comp_release_ms", "Спад, мс", 10., 1000., 5.),
            ("comp_makeup_db", "Компенсация, дБ", -12., 24., 0.5),
            ("deess_enabled", "Деэссер", 0., 0., 0.),
            ("deess_freq", "Частота, Гц", 2500., 14000., 50.),
            ("deess_threshold_db", "Порог, дБ", -65., 0., 1.),
            ("deess_max_db", "Подавление, дБ", 0., 24., 0.5),
            ("limit_enabled", "Лимитер", 0., 0., 0.),
            ("limit_ceiling_db", "Потолок, дБ", -18., 0., 0.1),
            ("limit_release_ms", "Спад, мс", 5., 500., 5.),
        ] {
            let field = format!("{p}/{k}");
            if inc == 0. {
                r.push(self.boolean(&field, l))
            } else {
                r.push(row(l, "", Slide(field, min, max, inc)))
            }
        }
        r.push(row(
            "Настройки DSP",
            "Сбросить",
            confirm(
                "Сбросить обработку канала?",
                Set(p, json!(crate::dsp::DspParams::default())),
            ),
        ))
    }
    fn plugin_rows(&self, r: &mut Vec<Row>) {
        r.push(row("Встроенная обработка", "DSP   ›", Go(Page::Dsp)));
        for v in list(&strip(&self.cfg, self.selected)["vst3"]) {
            let id = txt(&v["slot_id"]).to_string();
            r.push(row(
                txt(&v["info"]["name"]),
                "Открыть редактор",
                Vst("open", id.clone()),
            ));
            r.push(switch(
                "Обход плагина",
                flag(&v["bypassed"]),
                Vst("toggle", id.clone()),
            ));
            r.push(row(
                "Убрать из цепочки",
                "Удалить",
                confirm("Удалить плагин с канала?", Vst("remove", id)),
            ))
        }
        r.push(group("Каталог VST3"));
        r.push(row("Найти новые плагины", "Обновить", Command("vst")));
        r.push(row(
            "Повторная проверка всех плагинов",
            "Сканировать",
            Command("rescan"),
        ));
        r.push(row("Добавить каталог", "Выбрать папку", Command("folder")));
        r.push(row(
            "Указать путь вручную",
            "+ Путь",
            Edit("@folder".into()),
        ));
        for (i, p) in list(&self.cfg["vst3_paths"]).iter().enumerate() {
            let mut paths = list(&self.cfg["vst3_paths"]).to_vec();
            paths.remove(i);
            r.push(row(
                txt(p),
                "Удалить путь",
                confirm(
                    "Убрать папку из поиска?",
                    Set("/vst3_paths".into(), json!(paths)),
                ),
            ))
        }
        for plugin in list(&self.plugins) {
            r.push(row(
                &format!(
                    "{}    ·    {}",
                    txt(&plugin["name"]),
                    txt(&plugin["vendor"])
                ),
                "+ Добавить",
                Vst("add", txt(&plugin["cid_hex"]).into()),
            ))
        }
    }
}
impl Ui {
    pub(super) fn panel(&self) -> (String, Vec<Row>) {
        let mut rows = Vec::new();
        let title = if let Some((p, items)) = &self.choices {
            for (s, v) in items {
                rows.push(row(
                    s,
                    if self.cfg.pointer(p) == Some(v) {
                        "Выбрано"
                    } else {
                        "Выбрать"
                    },
                    Set(p.clone(), v.clone()),
                ))
            }
            "Выберите вариант".into()
        } else {
            let name = txt(&strip(&self.cfg, self.selected)["name"]);
            match self.page {
                Page::Sources => {
                    self.routes(&mut rows);
                    format!("Источники    /    {name}")
                }
                Page::Apps => {
                    self.routes(&mut rows);
                    "Приложения".into()
                }
                Page::Audio => {
                    self.audio(&mut rows);
                    "Аудио и устройства".into()
                }
                Page::Midi => {
                    self.midi_rows(&mut rows);
                    "MIDI и назначения".into()
                }
                Page::Echo => {
                    self.echo_rows(&mut rows);
                    "Антиэхо".into()
                }
                Page::Dsp => {
                    self.dsp_rows(&mut rows);
                    format!("Обработка    /    {name}")
                }
                Page::Plugins => {
                    self.plugin_rows(&mut rows);
                    format!("VST3    /    {name}")
                }
                Page::Mixer => "Микшер".into(),
            }
        };
        (title, rows)
    }
}
