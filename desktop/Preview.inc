// Included in the public section of Mixer only for the SonataPreview target.
bool previewScene(const var &view, const File &png, const String &scene, int width, int height) {
    // Exercise the same view and telemetry paths as the engine without opening any devices.
    auto packet = var(new DynamicObject());
    auto levels = var(new DynamicObject());
    auto telemetry = var(new DynamicObject());
    auto signal = [&](const String &id, double left, double right) {
        levels.getDynamicObject()->setProperty(Identifier(id), Array<var>{var(left), var(right)});
        auto stats = var(new DynamicObject());
        stats.getDynamicObject()->setProperty("gate_open", true);
        stats.getDynamicObject()->setProperty("comp_gr_db", 5.3);
        stats.getDynamicObject()->setProperty("deess_gr_db", 2.8);
        stats.getDynamicObject()->setProperty("limit_gr_db", 1.1);
        telemetry.getDynamicObject()->setProperty(Identifier(id), stats);
    };
    const auto count = view["strips"].size();
    const double amplitude[]{.58, .12, .07, .42, .29, .16, .08, .36};
    for (int i = 0; i < count; ++i) {
        auto id = i == 0 ? String("mic") : "ch" + String(i - 1);
        const auto v = amplitude[i % 8];
        signal(id, v, v * .83);
    }
    signal("personal", .62, .53);
    signal("stream", .49, .43);
    signal("music", .32, .27);
    signal("mic_fx", .51, .49);
    packet.getDynamicObject()->setProperty("peaks", levels);
    packet.getDynamicObject()->setProperty("dsp", telemetry);
    packet.getDynamicObject()->setProperty("view", view);

    if (scene == "bottom") {
        look.bottom = true;
        look.cap = Col(0xffffa95f);
        look.meter = Col(0xff60d4bc);
    }
    if (scene == "floating")
        look.masterMode = 1;
    if (scene == "channel")
        channelPopup = 0;
    if (scene.startsWith("appearance")) {
        appearanceOpen = true;
        if (scene == "appearance-rgb")
            lookPicker = 0;
    }
    setSize(width, height);
    consume(packet);
    if (scene == "compressor")
        fxAction({{}, "rack_select", FxComp});
    if (scene == "vst3")
        fxAction({{}, "rack_select", FxPlugins});
    if (scene == "eq")
        fxAction({{}, "rack_select", FxEq});
    if (scene == "midi-options")
        sendAction({{}, "mid_options"});
    if (scene == "midi-conflict") {
        sendAction({{}, "mid_edit", 0, 0, "CC 1/28"});
        midiNumberField.setText("30", false);
        applyMidiEdit();
    }

    bool passed = true;
    auto check = [&](bool ok, const String &message) {
        if (!ok) {
            std::cerr << scene.toRawUTF8() << ": " << message.toRawUTF8() << '\n';
            passed = false;
        }
    };
    check(engine == nullptr, "unexpected engine session");
    check(surface.isValid() && surface.getBounds() == getLocalBounds(), "invalid backing surface");
    check(!actions.empty(), "no active controls");
    if (scene == "routing") {
        int liveMusic = 0, faders = 0;
        for (const auto &m : meters) {
            if (m.stripIndex == 3 && m.mixIndex == 1 && m.lit > 0)
                ++liveMusic;
            check(m.stripIndex != 1 && !(m.stripIndex == 3 && m.mixIndex == 0),
                  "silent lane retained a meter");
        }
        check(liveMusic == 2, "Music Mix lost its stereo meter when Stream was disabled");
        for (const auto &s : sliders) {
            if (s.cmd == "fader" && (s.i == 1 || s.i == 3)) {
                ++faders;
                check(s.muted == (s.i == 1 || s.t == 0), "wrong mute state for " + s.key);
            }
            if (s.key == "bus:1")
                check(s.muted, "zero master was not muted");
        }
        check(faders == 4, "missing test faders");
        dragSlider = 0;
        const auto key = sliders.at(0).key;
        rebuild();
        check(dragSlider >= 0 && sliders[dragSlider].key == key, "mute transition interrupted drag");
        dragSlider = -1;
    }
    if (scene == "midi-conflict")
        check(midiWarning.startsWith(u8("CC уже занят")) && midiNumberField.isVisible() &&
                  midiChannelField.isVisible(),
              "binding conflict was not shown in the editor");
    if (scene == "midi-options")
        check(midiOptions && !search.isVisible(), "settings did not open");
    if (scene == "compressor")
        check(compCurveActive && sliders.size() == 5, "incomplete compressor");
    if (scene == "eq")
        check(eqGraph.active && sliders.size() == 7, "incomplete EQ");
    if (scene == "vst3") {
        check(search.isVisible(), "missing VST3 search");
        auto hasAction = [&](const String &cmd, const String &id) {
            return std::any_of(actions.begin(), actions.end(), [&](const Action &a) {
                if (a.name != cmd || a.s != id)
                    return false;
                const auto hit = findAction(a.bounds.getCentre());
                return hit && hit->name == cmd && hit->s == id;
            });
        };
        check(hasAction("vst_add", "demo-c") && hasAction("vst_open", "slot-1") &&
                  hasAction("vst_toggle", "slot-1") && hasAction("vst_remove", "slot-1"),
              "incomplete VST3 slot controls");
        check(fxRows.size() == 7 && fxRows[1].key == "slot-1" && fxRows[5].key == "slot-2" &&
                  fxRows[6].stage == FxLimit, "incorrect mixed chain order");
        int moves = 0;
        for (const auto &a : actions) {
            if (a.name != "rack_move") continue;
            auto hit = findAction(a.bounds.getCentre());
            check(hit && hit->name == a.name && hit->i == a.i && hit->t == a.t &&
                      std::abs(a.i - a.t) == 1 && isPositiveAndBelow(a.t, int(fxRows.size())),
                  "incorrect move destination or hit area");
            ++moves;
        }
        check(moves == 12, "invalid arrow count");
        if (fxRows.size() == 7) {
            fxPress = findAction(fxRows[1].bounds.getCentre());
            dragFx(fxRows.back().bounds.getCentre());
            check(fxPress && fxPress->name == "vst_open" && fxPress->t == 1 && fxDestination == 6,
                  "drag did not target the final row");
            if (fxPress) releaseFx({0, 0});
            check(!fxPress && !fxDragging, "drop outside the chain did not cancel");
        }
    }
    for (const auto &component : {&search, &editor, &midiChannelField, &midiNumberField})
        if (component->isVisible())
            check(!component->getBounds().isEmpty() && getLocalBounds().contains(component->getBounds()),
                  "editor outside viewport: " + component->getBounds().toString());
    if (scene == "mixer" || scene == "bottom" || scene == "narrow" || scene == "wide" || scene == "nine" ||
        scene == "floating") {
        if (scene == "nine")
            check(count == 9 && !roomForMaster, "expected nine strips and an undocked master");
        std::vector<int> lanes(count * 2);
        for (const auto &s : sliders) {
            if (s.cmd != "fader")
                continue;
            if (s.i < 0 || s.i >= count || s.t < 0 || s.t > 1) {
                check(false, "unknown fader index " + s.key);
                continue;
            }
            ++lanes[2 * s.i + s.t];
            check(!s.hitBounds.isEmpty() && getLocalBounds().contains(s.hitBounds) &&
                      !s.trackBounds.isEmpty() && getLocalBounds().contains(s.trackBounds),
                  "missing or clipped fader " + s.key + " " + s.hitBounds.toString());
        }
        for (int i = 0; i < count; ++i) {
            check(lanes[2 * i] == 1 && lanes[2 * i + 1] == 1,
                  "expected a pair of faders on strip " + String(i));
            Box stripBounds;
            for (const auto &s : sliders)
                if (s.cmd == "fader" && s.i == i)
                    stripBounds = stripBounds.getUnion(s.hitBounds);
            int routes = 0;
            for (const auto &a : actions)
                if (a.name == "button" && a.i == i && a.t >= 4 && a.t <= 6) {
                    ++routes;
                    check(std::abs(a.bounds.getCentreX() - stripBounds.getCentreX()) <= 1,
                          "routing misaligned on strip " + String(i));
                }
            check(routes == 3, "expected three routing cells on strip " + String(i));
        }
    }
    Image frame(Image::RGB, width, height, true, SoftwareImageType{});
    {
        Graphics g(frame);
        paintEntireComponent(g, true);
    }
    MemoryOutputStream data;
    PNGImageFormat encoder;
    check(encoder.writeImageToStream(frame, data) && png.replaceWithData(data.getData(), data.getDataSize()),
          "cannot write " + png.getFullPathName());
    std::cout << scene.toRawUTF8() << " " << width << "x" << height << " controls=" << actions.size()
              << " sliders=" << sliders.size() << " meters=" << meters.size() << (passed ? " OK" : " FAILED")
              << '\n';
    return passed;
}
