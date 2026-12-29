// Included in Mixer. The UI profile is independent of the Rust engine's audio configuration.
struct Appearance {
    bool bottom = false;
    Col cap{0xffc3c6cb}, meter{0xff07aff4};
    int tint = 0, masterWidth = 0, masterMode = 0;
} look;

std::optional<Appearance> initialLook;
int lookPicker = -1;
const Col lookPresets[6]{Col(0xffc3c6cb), Col(0xff07aff4), Col(0xff60d4bc),
                         Col(0xffffa95f), Col(0xffff6f80), Col(0xffb397fa)};

static File appearanceFile() {
    return File::getSpecialLocation(File::userApplicationDataDirectory).getChildFile("Sonata").getChildFile("sonata-appearance.json");
}

void loadLook() {
    const auto file = appearanceFile();
    if (!file.existsAsFile())
        return;
    const auto settings = JSON::parse(file.loadFileAsString());
    if (!settings.isObject())
        return;
    auto readColour = [](String s, Col fallback) {
        if (s.length() == 7 && s.startsWithChar('#') && s.substring(1).containsOnly("0123456789abcdefABCDEF"))
            return Col(0xff000000u | static_cast<juce::uint32>(s.substring(1).getHexValue32()));
        return fallback;
    };
    look.bottom = settings["navigation"].toString() == "bottom";
    look.cap = readColour(settings["cap"].toString(), look.cap);
    look.meter = readColour(settings["meter"].toString(), look.meter);
    look.tint = jlimit(0, 18, int(settings["tint"]));
    look.masterMode = jlimit(0, 2, int(settings["masterMode"]));
    const int width = int(settings["masterWidth"]);
    look.masterWidth = width > 0 ? jlimit(227, 440, width) : 0;
}

void saveLook() {
    auto *obj = new DynamicObject();
    var settings(obj);
    obj->setProperty("navigation", look.bottom ? "bottom" : "side");
    obj->setProperty("cap", "#" + look.cap.toDisplayString(false));
    obj->setProperty("meter", "#" + look.meter.toDisplayString(false));
    obj->setProperty("tint", look.tint);
    obj->setProperty("masterMode", look.masterMode);
    obj->setProperty("masterWidth", look.masterWidth);
    if (!appearanceFile().replaceWithText(JSON::toString(settings)))
        statusText = u8("Не удалось сохранить sonata-appearance.json");
}

// Each bar has a larger hit area than its painted groove. Use the same inset for dragging.
void lookBar(Graphics &g, Box area, int id, int value, int lo, int hi, Col start, Col end) {
    auto track = area.reduced(7, 0).withSizeKeepingCentre(area.getWidth() - 14, 5);
    const float t = float(value - lo) / float(hi - lo);
    const int x = track.getX() + roundToInt(track.getWidth() * t);
    if (start == end) {
        box(g, track, Col(0xff18191c), 2.5f);
        box(g, track.withRight(x), start, 2.5f);
    } else {
        g.setGradientFill(
            ColourGradient(start, float(track.getX()), 0.f, end, float(track.getRight()), 0.f, false));
        g.fillRoundedRectangle(track.toFloat(), 2.5f);
    }
    g.setColour(Col(0xff121315));
    g.fillEllipse(float(x - 7), float(area.getCentreY() - 7), 14.f, 14.f);
    g.setColour(Col(0xffdce2e7));
    g.fillEllipse(float(x - 6), float(area.getCentreY() - 6), 12.f, 12.f);
    hit(area, "look.bar", id);
}

void drawAppearance(Graphics &g, Box bounds) {
    if (!initialLook)
        initialLook = look;
    const Col accent(0xff53c3fc), soft(0xffc6cbd0), panelBg(0xff303134);
    g.fillAll(Col(0xb6090a0c));
    const Box panel = bounds.withSizeKeepingCentre(430, 364 + (lookPicker >= 0 ? 108 : 0));
    hit(bounds, "look.close");
    hit(panel, "look.block");
    box(g, panel.expanded(1), Col(0xff131415), 7);
    box(g, panel, panelBg, 6);
    auto body = panel;
    auto header = body.removeFromTop(46);
    shine(g, header, Col(0xff3b3c3f), Col(0xff343538), 5, lineSoft);
    g.setColour(Col(0xff191a1c));
    g.fillRect(header.withTrimmedTop(header.getHeight() - 1));
    header.reduce(14, 0);
    auto closeBtn = header.removeFromRight(28);
    icon(g, "x", closeBtn.withSizeKeepingCentre(18, 18), soft);
    hit(closeBtn, "look.close");
    label(g, header.withTrimmedLeft(4), u8("Вид микшера"), 16.f, ink, true, Justification::centredLeft);

    body.reduce(18, 0);
    body.removeFromTop(8);
    auto row = [&](const String &caption) {
        auto r = body.removeFromTop(40);
        label(g, r.removeFromLeft(132), caption, 13.5f, ink, false, Justification::centredLeft);
        return r;
    };
    auto option = [&](Box area, const String &text, const String &cmd, int value, bool selected) {
        auto b = area.reduced(1, 0).withSizeKeepingCentre(area.getWidth() - 2, 30);
        box(g, b, selected ? Col(0xff284758) : Col(0xff242528), 4, selected ? Col(0xff4686a5) : lineSoft);
        label(g, b, text, 12.5f, selected ? Col(0xff9fddff) : soft, selected);
        hit(b, cmd, value);
    };

    auto nav = row(u8("Навигация"));
    option(nav.removeFromLeft(130), u8("Слева"), "look.nav", 0, !look.bottom);
    option(nav, u8("Снизу"), "look.nav", 1, look.bottom);

    for (int which = 0; which < 2; ++which) {
        const auto current = which ? look.meter : look.cap;
        auto palette = row(which ? u8("Индикаторы") : u8("Фейдеры"));
        for (int j = 0; j < 6; ++j) {
            auto slot = palette.removeFromLeft(34);
            auto dot = slot.withSizeKeepingCentre(22, 22).toFloat();
            g.setColour(lookPresets[j]);
            g.fillEllipse(dot);
            if (lookPresets[j] == current) {
                g.setColour(ink);
                g.drawEllipse(dot.expanded(2.5f), 1.4f);
                icon(g, "check", slot.withSizeKeepingCentre(13, 13), Col(0xff172127), 2.4f);
            }
            hit(slot, "look.swatch", which, j);
        }
        auto custom = palette.reduced(3, 5);
        box(g, custom, Col(0xff202123), 4, lookPicker == which ? accent : lineStrong);
        box(g, custom.reduced(5, 6).removeFromLeft(18), current, 2, lineSoft);
        icon(g, "edit", custom.removeFromRight(24).withSizeKeepingCentre(14, 14), soft);
        hit(palette, "look.custom", which);

        if (lookPicker != which)
            continue;
        auto picker = body.removeFromTop(108).reduced(0, 3);
        box(g, picker, Col(0xff242528), 4, lineSoft);
        picker.reduce(10, 6);
        auto preview = picker.removeFromLeft(95);
        box(g, preview.reduced(9, 6).withHeight(44), current, 4, lineStrong);
        monoLabel(g, preview.withTrimmedTop(50), "#" + current.toDisplayString(false), 13.f, soft);
        picker.removeFromLeft(12);
        const int rgb[]{current.getRed(), current.getGreen(), current.getBlue()};
        for (int j = 0; j < 3; ++j) {
            auto bar = picker.removeFromTop(30);
            auto componentColour = [&](int v) {
                return Col::fromRGB(juce::uint8(j == 0 ? v : rgb[0]), juce::uint8(j == 1 ? v : rgb[1]),
                                    juce::uint8(j == 2 ? v : rgb[2]));
            };
            monoLabel(g, bar.removeFromLeft(24), j == 0 ? "R" : j == 1 ? "G" : "B", 13.f, soft);
            monoLabel(g, bar.removeFromRight(38), String(rgb[j]), 12.5f, ink);
            lookBar(g, bar, j + 2, rgb[j], 0, 255, componentColour(0), componentColour(255));
        }
    }

    auto masterRow = row(u8("Мастер"));
    option(masterRow.removeFromLeft(64), u8("Авто"), "look.mode", 0, look.masterMode == 0);
    option(masterRow.removeFromLeft(125), u8("Поверх микшера"), "look.mode", 1, look.masterMode == 1);
    option(masterRow, u8("Скрыт"), "look.mode", 2, look.masterMode == 2);

    auto widthRow = row(u8("Ширина мастера"));
    option(widthRow.removeFromLeft(54), u8("Авто"), "look.auto", 0, look.masterWidth == 0);
    widthRow.removeFromLeft(8);
    monoLabel(g, widthRow.removeFromRight(42), look.masterWidth ? String(look.masterWidth) : u8("—"), 13.f,
              soft);
    lookBar(g, widthRow, 0, look.masterWidth ? jlimit(227, 440, look.masterWidth) : 227, 227, 440, accent,
            accent);
    auto tintRow = row(u8("Оттенок каналов"));
    monoLabel(g, tintRow.removeFromRight(42), String(look.tint) + "%", 13.f, soft);
    lookBar(g, tintRow, 1, look.tint, 0, 18, accent, accent);

    body.removeFromTop(4);
    g.setColour(lineSoft);
    g.fillRect(body.removeFromTop(1));
    body.removeFromTop(13);
    auto footer = body.removeFromTop(36);
    auto reset = footer.removeFromLeft(186);
    shine(g, reset, Col(0xff464749), Col(0xff36373a), 4, lineSoft);
    label(g, reset, u8("Восстановить вид"), 13.5f, ink, true);
    hit(reset, "look.reset");
    auto accept = footer.withTrimmedLeft(10);
    box(g, accept, accent, 4, lineStrong);
    label(g, accept, u8("Готово"), 13.5f, Col(0xff102332), true);
    hit(accept, "look.apply");
}

void changeLookBar(const Action &a, int mouseX) {
    const auto track = a.bounds.reduced(7, 0);
    const auto t = jlimit(0.f, 1.f, float(mouseX - track.getX()) / jmax(1, track.getWidth()));
    if (a.i == 0)
        look.masterWidth = 227 + roundToInt(t * 213.f);
    else if (a.i == 1)
        look.tint = roundToInt(t * 18.f);
    else if (lookPicker >= 0) {
        auto &c = lookPicker ? look.meter : look.cap;
        const auto v = juce::uint8(roundToInt(t * 255.f));
        c = Col::fromRGB(a.i == 2 ? v : c.getRed(), a.i == 3 ? v : c.getGreen(), a.i == 4 ? v : c.getBlue());
    }
    rebuild();
}

bool appearanceDrag(const MouseEvent &e) {
    if (auto a = findAction(e.getMouseDownPosition()); a && a->name == "look.bar")
        changeLookBar(*a, e.x);
    return true;
}

bool appearanceAction(const Action &a) {
    if (!a.name.startsWith("look."))
        return false;
    if (a.name == "look.block")
        return true;
    if (a.name == "look.bar") {
        changeLookBar(a, getMouseXYRelative().x);
        return true;
    }
    if (a.name == "look.apply" || a.name == "look.close") {
        if (a.name == "look.apply")
            saveLook();
        else if (initialLook)
            look = *initialLook;
        appearanceOpen = false;
        initialLook.reset();
        lookPicker = -1;
    } else if (a.name == "look.nav") {
        look.bottom = a.i != 0;
    } else if (a.name == "look.swatch") {
        (a.i ? look.meter : look.cap) = lookPresets[a.t];
    } else if (a.name == "look.custom") {
        lookPicker = lookPicker == a.i ? -1 : a.i;
    } else if (a.name == "look.mode") {
        look.masterMode = a.i;
    } else if (a.name == "look.auto") {
        look.masterWidth = 0;
    } else if (a.name == "look.reset") {
        look = Appearance{};
        lookPicker = -1;
    }
    rebuild();
    return true;
}
