// Native Sonata console. Included in Mixer so hit testing, meters and model commands
// share the same engine session as the settings, MIDI and effects panels.
Box floatingBox, masterBounds, masterGrip, masterEdge, masterArea, masterOrigin;
int masterDrag = 0, floatX = -1, floatY = 6, channelPopup = -1;
bool roomForMaster = true;
const Col separator{0xff17181a}, accentBlue{0xff58c1ff}, checkTeal{0xff68c9ce};

void drawSegmentedMeter(Graphics &g, const Meter &m) const {
    if (m.lit <= 0 && m.peakPx <= 0)
        return;
    auto b = m.bounds;
    const bool vertical = b.getHeight() > b.getWidth();
    const float x = float(b.getX()), y = float(b.getBottom());
    const int extent = vertical ? b.getHeight() : b.getWidth();
    ColourGradient fill(look.meter.darker(.38f), x, y, look.meter.interpolatedWith(Colours::white, .26f),
                        vertical ? x : float(b.getRight()), vertical ? float(b.getY()) : y, false);
    fill.addColour(.65, look.meter);
    g.setGradientFill(fill);
    g.fillRect(vertical ? b.withTop(b.getBottom() - m.lit) : b.withWidth(m.lit));
    if (m.peakPx >= 2) {
        g.setColour(m.peakPx >= extent ? hot : look.meter.interpolatedWith(Colours::white, .50f));
        if (vertical)
            g.fillRect(b.getX(), b.getBottom() - m.peakPx, b.getWidth(), 2);
        else
            g.fillRect(b.getX() + m.peakPx - 2, b.getY(), 2, b.getHeight());
    }
}

void metalCap(Graphics &g, Box cap, bool horizontal, bool muted) const {
    const auto c = muted ? look.cap.interpolatedWith(lower, .62f) : look.cap;
    box(g, cap.translated(0, 2).expanded(1), Col(0x70000000), 3);
    box(g, cap, Col(0xff151618), 3);
    auto inner = cap.reduced(1);
    float x = float(inner.getX()), y = float(inner.getY());
    ColourGradient bevel(c.brighter(.45f), x, y, c.darker(.55f), horizontal ? float(inner.getRight()) : x,
                         horizontal ? y : float(inner.getBottom()), false);
    bevel.addColour(.06, c.darker(.20f));
    bevel.addColour(.14, c.interpolatedWith(Colours::white, .4f));
    bevel.addColour(.48, c.darker(.28f));
    bevel.addColour(.83, c.brighter(.31f));
    g.setGradientFill(bevel);
    g.fillRoundedRectangle(inner.toFloat(), 2);
    g.setColour(Col(0x20111419));
    int length = horizontal ? inner.getWidth() : inner.getHeight();
    for (int d = 3; d < length - 2; d += 3)
        if (horizontal)
            g.fillRect(inner.getX() + d, inner.getY() + 2, 1, inner.getHeight() - 4);
        else
            g.fillRect(inner.getX() + 2, inner.getY() + d, inner.getWidth() - 4, 1);
    auto mark = horizontal ? inner.withSizeKeepingCentre(2, inner.getHeight())
                           : inner.withSizeKeepingCentre(inner.getWidth(), 2);
    g.setColour(Col(0xaaffffff));
    g.fillRect(mark.translated(horizontal ? 1 : 0, horizontal ? 0 : 1));
    g.setColour(Col(0xff1a1b1e));
    g.fillRect(mark);
}

void drawFader(Graphics &g, const SliderWidget &s, double value) const {
    auto t = s.trackBounds;
    const int y = t.getBottom() - roundToInt(value * t.getHeight());
    metalCap(g, {t.getCentreX() - s.capWidth / 2, y - 22, s.capWidth, 44}, false, s.muted);
    auto read = s.labelBounds;
    const bool atBottom = s.value <= .1;
    box(g, read, atBottom ? Col(0xff50282e) : Col(0xff202123), 3);
    const auto &ch = state["strips"][s.i];
    const bool musicOnly = s.t && bool(ch["stream_muted"]) && bool(ch["music_send"]);
    Col c = atBottom ? hot : s.muted ? dim : busColours[musicOnly ? 2 : s.t];
    if (read.getWidth() >= 39) {
        const bool compact = read.getWidth() < 46;
        auto slot = read.removeFromLeft(compact ? 14 : 17);
        const int size = compact ? 11 : 13;
        icon(g, musicOnly ? "music" : s.t ? "stream" : "ears", slot.withSizeKeepingCentre(size, size), c, 1.45f);
    }
    label(g, read, String(roundToInt(s.value)) + "%", read.getWidth() < 34 ? 12.5f : 14.f,
          atBottom ? hot : s.muted ? dim : ink, true);
}
void drawBusLevel(Graphics &g, const SliderWidget &s, double value) const {
    auto b = s.trackBounds;
    const int w = roundToInt(value * b.getWidth());
    auto line = b.withSizeKeepingCentre(b.getWidth(), 4);
    box(g, line, separator, 2);
    if (w > 0)
        box(g, line.withWidth(w), s.colour, 2);
    metalCap(g, {b.getX() + w - 14, b.getCentreY() - 9, 28, 18}, true, s.muted);
    label(g, s.labelBounds, String(roundToInt(s.value)) + "%", 16, ink, true, Justification::centredRight);
    monoLabel(g, s.dbLabelBounds, formatBusDb(s.value), 12.f, dim, false, Justification::centredRight);
}

void surfaceKey(Graphics &g, Box area, String name, Action a, Col pressed = {}, String glyph = {}) {
    bool active = !pressed.isTransparent();
    if (active)
        box(g, area, pressed, 4, separator);
    else
        shine(g, area, Col(0xff464749), Col(0xff36373a), 4, separator);
    auto fg = pressed == gold ? separator : ink;
    if (glyph.isEmpty())
        label(g, area, name, 14, fg, true);
    else
        icon(g, glyph, area.withSizeKeepingCentre(16, 16), active ? accentBlue : dim);
    if (a.name == "button" && isArmed(a.i, a.t)) {
        g.setColour(gold);
        g.drawRoundedRectangle(area.toFloat().reduced(1), 4, 2);
    }
    hit(area, a.name, a.i, a.t, a.s, a.k);
}
bool isArmed(int i, int slot) const {
    return state["armed"].isArray() && int(state["armed"][0]) == i && int(state["armed"][1]) == slot;
}

void navItem(Graphics &g, Box b, bool bottom, String glyph, String name, String action, bool active = false) {
    auto c = active ? ink : Col(0xffc2c6ce);
    if (active) {
        g.setColour(Col(0xff2c3941));
        g.fillRect(b);
        g.setColour(accentBlue);
        g.fillRect(bottom ? b.withHeight(3) : b.withWidth(3));
    }
    if (bottom) {
        auto text = b.reduced(5, 0);
        auto symbol = text.removeFromLeft(22);
        icon(g, glyph, symbol.withSizeKeepingCentre(17, 17), active ? accentBlue : c);
        label(g, text, name, 14, c, true);
    } else {
        icon(g, glyph, b.withSizeKeepingCentre(21, 21).translated(0, -10),
             active || action == "learn" ? accentBlue : c);
        label(g, b.withSizeKeepingCentre(b.getWidth(), 20).translated(0, 13), name, 13.3f, c, active);
    }
    hit(b, action);
}

void logo(Graphics &g, Box b, bool bottom) {
    const auto mark = bottom ? b.removeFromLeft(34) : b.removeFromTop(44);
    const auto pathBox = mark.withSizeKeepingCentre(30, 30).translated(0, bottom ? 0 : 4);
    auto wave = [&](const char *svg, Col c) {
        g.setColour(c);
        g.strokePath(Drawable::parseSVGPath(svg),
                     PathStrokeType(2.2f, PathStrokeType::curved, PathStrokeType::rounded),
                     AffineTransform::translation(float(pathBox.getX()), float(pathBox.getY())));
    };
    wave("M6 10A10.4 10.4 0 0 1 24 10", mint);
    wave("M24 20A10.4 10.4 0 0 1 6 20", blue);
    wave("M3 15C7 15 7 8 11 8S16 22 20 22 23 15 27 15", ink);
    label(g, b, "Sonata", bottom ? 20.f : 18.f, ink, true);
}

Box chrome(Graphics &g, int w, int h, bool masterVisible, bool bottom) {
    g.fillAll(bg);
    Box work(0, 0, w, h);
    auto footer = work.removeFromBottom(32);
    auto nav = bottom ? work.removeFromBottom(54) : work.removeFromLeft(82);
    g.setColour(Col(0xff212225));
    g.fillRect(nav);
    g.setColour(separator);
    g.fillRect(bottom ? nav.withHeight(1) : nav.withLeft(nav.getRight() - 1));
    logo(g, bottom ? nav.removeFromLeft(108).reduced(4, 0) : nav.removeFromTop(77), bottom);
    const int sizes[]{97, 117, 81, 73, 71};
    int step = jmin(62, (nav.getHeight() - 12) / 9);
    if (!bottom)
        nav.removeFromTop(9);
    for (int j = 0; j < 5; ++j)
        navItem(g, bottom ? nav.removeFromLeft(sizes[j]) : nav.removeFromTop(step), bottom, pageIcons[j],
                pageLabels[j], pageKeys[j], page == pageKeys[j] && !bool(state["choices"]));
    if (!bottom)
        nav.removeFromBottom(7);
    auto endButton = [&](int size, String glyph, String title, String action, bool on = false) {
        navItem(g, bottom ? nav.removeFromRight(size) : nav.removeFromBottom(step), bottom, glyph, title,
                action, on);
    };
    if (!inPanel) {
        endButton(64, "gear", u8("Вид"), "appearance");
        endButton(105, "learn", bool(state["learn"]) ? u8("Отмена") : "MIDI Learn", "learn",
                  bool(state["learn"]));
        if (!masterVisible)
            endButton(93, "panel", u8("Мастер"), "showMaster");
        if (state["strips"].size() < 9)
            endButton(82, "plus", u8("Канал"), "add");
    }

    auto info = footer.reduced(12, 0);
    const bool asio = bool(state["asio"]), err = state["error"].toString().isNotEmpty();
    auto device = info.removeFromLeft(asio ? 192 : 116);
    g.setColour(err ? hot : okGreen);
    g.fillEllipse(device.removeFromLeft(11).withSizeKeepingCentre(7, 7).toFloat());
    auto hz = double(state["rate"]) / 1000.;
    String descr = asio ? "ASIO" : "WASAPI";
    if (hz > 0)
        descr += u8("   ·   ") + String(hz, hz == std::floor(hz) ? 0 : 1) + u8(" кГц");
    if (asio)
        descr += u8("   ·   ") + String(double(state["latency"]), 1) + " ms";
    label(g, device, descr, 13.4f, ink, false, Justification::centredLeft);
    hit(device, "Audio");
    auto pause = info.removeFromRight(32);
    icon(g, bool(state["paused"]) ? "play" : "pause", pause.withSizeKeepingCentre(16, 16), dim);
    hit(pause, "pause");
    auto midiPort = info.removeFromRight(159);
    auto port = state["port"].toString();
    icon(g, "midi", midiPort.removeFromLeft(22).withSizeKeepingCentre(16, 16), port.isEmpty() ? dim : blue);
    label(g, midiPort,
          (port.isEmpty() ? String("MIDI") : port) + u8("  ·  ") + state["bindingsCount"].toString(), 13.5f,
          ink);
    hit(midiPort.expanded(11, 0), "Midi");
    if (state["learn"]) {
        auto option = [&](const char *name, int width, String cmd, bool enabled) {
            auto r = info.removeFromRight(width).reduced(2, 3);
            box(g, r, enabled ? Col(0xff304757) : face, 3);
            label(g, r, u8(name), 13, enabled ? accentBlue : ink, true);
            hit(r, cmd);
        };
        option("Отвязать", 77, "unlink", false);
        option("CC ±", 54, "relative", state["relative"]);
        option("Весь ряд", 76, "series", state["series"]);
    } else {
        for (int i = 0; i < state["strips"].size(); ++i)
            if (bool(state["strips"][i]["solo"])) {
                auto off = info.removeFromRight(107).reduced(3, 4);
                box(g, off, gold, 3);
                label(g, off, u8("Снять Solo"), 13, separator, true);
                hit(off, "unsolo");
                break;
            }
    }
    statusBounds = info.reduced(6, 0);
    return work;
}

void drawStrip(Graphics &g, Box rect, int i, bool soloed) {
    auto ch = state["strips"][i];
    auto colour = stripAccents[i % 9];
    const int width = rect.getWidth(), pad = width < 117 ? 5 : 9;
    const bool tight = width < 124;
    auto b = rect.withTrimmedRight(1);
    g.setColour(lower.interpolatedWith(colour, float(look.tint) / 100.f));
    g.fillRect(b);
    auto top = b.removeFromTop(78);
    g.setColour(colour.interpolatedWith(separator, .15f));
    g.fillRect(top);
    auto name = top.removeFromTop(39).reduced(pad, 0);
    hit(name, "channelPopup", i);
    icon(g, detectStripIcon(ch, i), name.removeFromLeft(tight ? 18 : 22).withSizeKeepingCentre(16, 16), ink);
    if (!tight)
        icon(g, "more", name.removeFromRight(14).withSizeKeepingCentre(14, 14), ink, 2.4f);
    label(g, name, ch["name"].toString(), width < 107 ? 13.f : (tight ? 14.5f : 16.f), ink, true,
          Justification::centredLeft);
    auto source = top.reduced(pad, 0).withHeight(30);
    box(g, source, Col(0x7812131c), 3);
    hit(source, "source", i);
    auto inner = source.reduced(6, 0);
    icon(g, "chevronDown", inner.removeFromRight(14).withSizeKeepingCentre(12, 12), ink.withAlpha(.8f),
         1.35f);
    auto assigned = ch["assignedApps"], running = ch["runningApps"];
    if (i > 0 && assigned.size() > 0) {
        StringArray apps;
        for (int j = 0; j < running.size(); ++j)
            apps.addIfNotAlreadyThere(running[j]["exe"].toString());
        for (int j = 0; j < assigned.size(); ++j)
            apps.addIfNotAlreadyThere(assigned[j].toString());
        const int slots = jlimit(1, 3, (inner.getWidth() - (apps.size() > 3 ? 22 : 0)) / 22);
        for (int a = 0; a < jmin(slots, apps.size()); ++a) {
            auto slot = inner.removeFromLeft(22).withSizeKeepingCentre(18, 18);
            if (appIcons.count(apps[a].toLowerCase()))
                drawAppIconBox(g, apps[a], slot, false, false);
            else {
                box(g, slot, Col(0x65262b31), 4, lineStrong);
                label(g, slot, apps[a].substring(0, 1).toUpperCase(), 14, ink, true);
            }
        }
        if (apps.size() > slots)
            label(g, inner, "+" + String(apps.size() - slots), 13, ink, true, Justification::centredLeft);
    } else {
        if (i == 0)
            icon(g, "audio", inner.removeFromLeft(20).withSizeKeepingCentre(15, 15), ink);
        label(g, inner, ch["source"].toString(), 13.2f, ink, true, Justification::centredLeft);
    }
    const int slots = int(ch["dspSlots"]), fxCount = slots + int(ch["plugins"]);
    const bool bypass = bool(ch["bypassAll"]);
    auto rack = b.removeFromTop(41).reduced(pad, 7);
    if (slots > 0) {
        auto power = rack.removeFromRight(23);
        icon(g, "power", power.withSizeKeepingCentre(14, 14), bypass ? dim : accentBlue);
        hit(power, "strip_bypass", i);
    }
    box(g, rack, Col(0x1023262a), 3, Col(0x21ffffff));
    hit(rack, "dsp", i);
    label(g, rack.withTrimmedLeft(7), "FX" + (fxCount ? String("  ") + String(fxCount) : String()), 13.5f,
          fxCount ? ink : dim, fxCount != 0, Justification::centredLeft);
    if (fxCount) {
        int n = jmin(5, fxCount, jmax(0, (rack.getWidth() - 39) / 6));
        for (int f = 0; f < n; f++) {
            g.setColour(f < slots && bypass ? dim : accentBlue);
            g.fillRect(rack.getRight() - 8 - f * 6, rack.getCentreY() - 4, 3, 8);
        }
    } else
        icon(g, "plus", rack.removeFromRight(25).withSizeKeepingCentre(13, 13), dim, 1.3f);
    auto keys = b.removeFromTop(42);
    g.setColour(lineSoft);
    g.fillRect(keys.withHeight(1));
    keys = keys.reduced(pad, 6);
    int gap = width < 116 ? 3 : 5;
    int size = (keys.getWidth() - 2 * gap) / 3;
    const auto &lanesMuted = ch["mutedLanes"];
    const bool silentStrip = bool(lanesMuted[0]) && bool(lanesMuted[1]);
    surfaceKey(g, keys.removeFromLeft(size), "M", {{}, "button", i, 2},
               bool(ch["stripMuted"]) ? red : silentStrip ? Col(0xff96333e) : Col());
    keys.removeFromLeft(gap);
    surfaceKey(g, keys.removeFromLeft(size), "S", {{}, "button", i, 3}, bool(ch["solo"]) ? gold : Col());
    keys.removeFromLeft(gap);
    bool linked = ch["linked"];
    surfaceKey(g, keys, {}, {{}, "link", i}, linked ? Col(0xff284758) : Col(), linked ? "link" : "unlink");

    auto read = b.removeFromBottom(43).reduced(pad, 0).withTrimmedTop(4).withHeight(30);
    auto lanes = b.reduced(pad, 0);
    const int split = lanes.getCentreX();
    g.setColour(separator);
    g.fillRect(split, b.getY() + 7, 1, b.getHeight() - 11);
    for (int l = 0; l < 2; l++) {
        bool silent = bool(lanesMuted[l]) || (soloed && !bool(ch["solo"]));
        int gapInner = tight ? 2 : 4;
        auto half = l ? lanes.withLeft(split + gapInner) : lanes.withRight(split - gapInner);
        auto travel = half.reduced(0, 23);
        const int meterWidth = jlimit(9, 31, roundToInt(half.getWidth() * .35f));
        auto pair = travel.removeFromLeft(meterWidth);
        g.setColour(Col(0xff111214));
        g.fillRect(pair);
        for (int channel = 0; channel < 2; ++channel) {
            auto vu = channel ? pair.withLeft(pair.getCentreX() + 1) : pair.withRight(pair.getCentreX());
            g.setColour(Col(0xff191a1c));
            g.fillRect(vu);
            if (!silent)
                meters.push_back({vu, ch["key"].toString(), channel, 0, 0, 0, i, l});
        }
        int cx = travel.getCentreX();
        for (int n = 0; n <= 20; ++n) {
            int tick = roundToInt(travel.getWidth() * (n % 2 ? .25f : .38f));
            g.setColour(n % 2 ? Col(0x20ffffff) : Col(0x45ffffff));
            g.fillRect(cx - tick, travel.getY() + n * travel.getHeight() / 20, 2 * tick, 1);
        }
        box(g, {cx - 2, travel.getY() - 2, 5, travel.getHeight() + 4}, Col(0xff101113), 2);
        SliderWidget f;
        f.key = "fader:" + String(i) + ":" + String(l);
        f.kind = SliderWidget::VerticalFader;
        f.hitBounds = half;
        f.trackBounds = travel;
        f.labelBounds = l ? read.withLeft(split + 2) : read.withRight(split - 2);
        f.repaintBounds = f.hitBounds.getUnion(f.labelBounds).expanded(2);
        f.capWidth = jlimit(17, 23, travel.getWidth() - 3);
        f.value = double(ch[mixFields[l]]) * 100.;
        f.defaultVal = 100;
        f.muted = silent;
        f.cmd = "fader";
        f.i = i;
        f.t = l;
        if (isArmed(i, 1 - l)) {
            g.setColour(gold);
            g.drawRoundedRectangle(half.toFloat().reduced(1), 4, 2);
        }
        sliders.push_back(f);
    }
}

void routing(Graphics &g, Box area, int dockWidth, int count) {
    g.setColour(deck);
    g.fillRect(area);
    g.setColour(separator);
    g.fillRect(area.withHeight(1));
    area = area.reduced(0, 9);
    auto legend = area.removeFromRight(dockWidth);
    const int header = 29, height = area.getHeight() - header;
    const char *names[] = {"Personal", "Stream", "Music Mix"};
    const char *symbols[] = {"ears", "stream", "music"};
    auto heading = legend.removeFromTop(header);
    g.setColour(face);
    g.fillRect(heading);
    auto legendLabel = [&](Box row, String symbol, String text) {
        row.removeFromLeft(13);
        icon(g, symbol, row.removeFromLeft(24).withSizeKeepingCentre(15, 15), dim, 1.4f);
        label(g, row, text, 14, ink, true, Justification::centredLeft);
    };
    if (dockWidth)
        legendLabel(heading, "route", u8("Роутинг"));
    for (int j = 0; dockWidth && j < 3; j++) {
        Box r(legend.getX(), legend.getY() + j * height / 3, legend.getWidth(), height / 3);
        legendLabel(r, symbols[j], names[j]);
        hit(r, j == 0 ? "ab" : "Audio");
    }
    for (int i = 0; i < count; i++) {
        auto ch = state["strips"][i];
        auto col = area.withLeft(area.getX() + area.getWidth() * i / count)
                       .withRight(area.getX() + area.getWidth() * (i + 1) / count);
        label(g, col.removeFromTop(header).reduced(3, 0), ch["name"].toString(), 13.5f, ink, true);
        for (int j = 0; j < 3; j++) {
            auto rect = col.withTop(col.getY() + j * height / 3)
                            .withBottom(col.getY() + (j + 1) * height / 3)
                            .reduced(5, 2);
            int action = j == 0 ? 5 : j == 1 ? 4 : 6;
            bool on = j == 2 ? bool(ch["music_send"]) : !bool(ch[j ? "stream_muted" : "personal_muted"]);
            box(g, rect, on ? Col(0xff31363a) : Col(0xff2b2c2f), 4, isArmed(i, action) ? gold : lineSoft);
            auto ring = rect.withSizeKeepingCentre(17, 17);
            // Without a dock, keep the grid aligned to the faders. The first
            // column doubles as the legend, with the entire cell still clickable.
            if (!dockWidth && i == 0) {
                auto caption = rect.reduced(7, 0).withSizeKeepingCentre(jmin(126, rect.getWidth() - 14),
                                                                        rect.getHeight());
                ring = caption.removeFromRight(18).withSizeKeepingCentre(17, 17);
                if (caption.getWidth() >= 91)
                    icon(g, symbols[j], caption.removeFromLeft(22).withSizeKeepingCentre(14, 14), dim);
                label(g, caption, names[j], 13, ink, true, Justification::centredLeft);
            }
            const bool muted = bool(ch["mutedLanes"][j == 0 ? 0 : 1]);
            g.setColour(!on ? Col(0xff585c62) : muted ? hot : checkTeal);
            if (on) {
                g.fillEllipse(ring.toFloat());
                icon(g, "check", ring.reduced(2), Col(0xff173338), 2.f);
            } else
                g.drawEllipse(ring.toFloat().reduced(.5f), 1);
            hit(rect, "button", i, action);
        }
    }
}

void masterBus(Graphics &g, Box card, int t) {
    const char *names[] = {"Personal", "Stream", "Music Mix"};
    const char *symbols[] = {"ears", "stream", "music"};
    const char *counts[] = {"personalFxCount", "streamFxCount", "musicFxCount"};
    const auto &cfg = state["master"];
    auto name = String(busNames[t]);
    const bool manual = bool(cfg[Identifier(name + "_muted")]);
    const bool muted = manual || double(cfg[Identifier(name + "_level")]) <= .001;
    auto c = busColours[t];
    const bool compact = card.getHeight() < 144;
    g.setColour(face);
    g.fillRect(card.withTrimmedBottom(1));
    auto content = card.reduced(12, compact ? 5 : 10);
    auto top = content.removeFromTop(27);
    surfaceKey(g, top.removeFromRight(30), "M", {{}, "mute", 0, t},
               manual ? red : muted ? Col(0xff96333e) : Col());
    top.removeFromRight(5);
    surfaceKey(g, top.removeFromRight(34), "FX", {{}, "master_fx", 0, t},
               int(state[counts[t]]) ? Col(0xff284758) : Col());
    if (!t) {
        auto listen = top.removeFromRight(26);
        icon(g, "stream", listen.withSizeKeepingCentre(15, 15),
             bool(cfg["monitor_stream"]) ? checkTeal : mutedTxt);
        hit(listen, "listen");
    }
    icon(g, symbols[t], top.removeFromLeft(22).withSizeKeepingCentre(17, 17), c);
    label(g, top, names[t], 16, ink, true, Justification::centredLeft);
    content.removeFromTop(compact ? 3 : 6);
    auto device = content.removeFromTop(compact ? 20 : 26);
    hit(device, "Audio");
    box(g, device, Col(0xff212225), 3);
    icon(g, "chevronDown", device.removeFromRight(24).withSizeKeepingCentre(12, 12), dim, 1.3f);
    label(g, device.withTrimmedLeft(7), state["outputs"][t], 13.5f, Col(0xffced1d5), false,
          Justification::centredLeft);
    auto vol = content.removeFromBottom(compact ? 26 : 34);
    const bool showScale = content.getHeight() >= 35;
    const int size = showScale ? jlimit(7, 22, (content.getHeight() - 20) / 2)
                               : jlimit(5, 11, (content.getHeight() - 6) / 2);
    auto pair = content.withSizeKeepingCentre(content.getWidth(), size * 2 + (showScale ? 17 : 2));
    for (int lane = 0; lane < 2; lane++) {
        auto r = pair.removeFromTop(size);
        label(g, r.removeFromLeft(12), lane ? "R" : "L", 11, dim);
        g.setColour(separator);
        g.fillRect(r);
        if (!muted || (!t && bool(cfg["monitor_stream"])))
            meters.push_back({r, name, lane, 0, 0, 0});
        pair.removeFromTop(2);
    }
    auto ticks = pair.withTrimmedLeft(12);
    if (showScale)
        for (int db : {-48, -36, -24, -12, -6, 0}) {
            int x = ticks.getX() + ticks.getWidth() * (db + 48) / 48;
            x = jlimit(ticks.getX() + 10, ticks.getRight() - 4, x);
            monoLabel(g, {x - 11, ticks.getY(), 22, 14}, String(db), 11.5f, db ? dim : hot);
        }
    SliderWidget f;
    f.key = "bus:" + String(t);
    f.cmd = "bus";
    f.t = t;
    f.value = double(cfg[Identifier(name + "_level")]) * 100.;
    f.defaultVal = 100;
    f.muted = muted;
    f.colour = c;
    f.repaintBounds = vol.expanded(2);
    auto text = vol.removeFromRight(55);
    f.hitBounds = vol;
    f.trackBounds = vol.reduced(15, 0);
    if (!compact)
        f.dbLabelBounds = text.removeFromBottom(14);
    f.labelBounds = text;
    sliders.push_back(f);
}

void masterPanel(Graphics &g, Box side, bool floating) {
    const auto cfg = state["master"];
    masterBounds = side;
    if (floating) {
        box(g, side.expanded(3), Col(0x70000000), 5);
        floatingBox = side.expanded(2);
        hit(floatingBox, "block");
    }
    g.setColour(separator);
    g.fillRect(side);
    auto body = side.withTrimmedLeft(2);
    const auto head = body.removeFromTop(39);
    g.setColour(Col(0xff262729));
    g.fillRect(head.withTrimmedBottom(1));
    auto row = head.reduced(5, 0);
    auto symbol = [&](String glyph, String command, bool on) {
        auto btn = row.removeFromRight(24);
        hit(btn, command);
        icon(g, glyph, btn.withSizeKeepingCentre(15, 15), on ? accentBlue : dim);
    };
    symbol("x", "hideMaster", false);
    if (roomForMaster)
        symbol("pin", "pinMaster", !floating);
    auto ab = row.removeFromRight(88);
    label(g, ab.withTrimmedRight(11), int(cfg["active_monitor"]) ? u8("Монитор B") : u8("Монитор A"), 13.5f,
          ink);
    hit(ab, "ab");
    icon(g, "chevronDown", ab.removeFromRight(12).withSizeKeepingCentre(11, 11), dim, 1.2f);
    masterGrip = row;
    auto handle = row.removeFromLeft(19);
    for (int r = -1; r <= 1; r++)
        for (int x = 0; x < 2; x++) {
            g.setColour(mutedTxt);
            g.fillRect(handle.getX() + 5 + x * 4, handle.getCentreY() + r * 5, 2, 2);
        }
    label(g, row, u8("Мастер"), 15, ink, true, Justification::centredLeft);
    auto mic = body.removeFromBottom(51);
    int h = body.getHeight();
    for (int t = 0; t < 3; ++t)
        masterBus(g, body.withTop(body.getY() + h * t / 3).withBottom(body.getY() + h * (t + 1) / 3), t);
    g.setColour(lower);
    g.fillRect(mic);
    mic = mic.reduced(12, 5);
    bool enabled = cfg["mic_fx_enabled"];
    auto toggle = mic.removeFromRight(40);
    drawToggleSwitch(g, toggle.withSizeKeepingCentre(35, 20), enabled && !bool(cfg["mic_fx_muted"]), blue);
    hit(toggle.expanded(3, 0), "mic_fx_btn");
    icon(g, "mic", mic.removeFromLeft(24).withSizeKeepingCentre(17, 17), hot);
    hit(mic, "Audio");
    label(g, mic.removeFromTop(22), "Mic FX", 15, ink, true, Justification::centredLeft);
    const bool blocked = enabled && state["strips"].size() > 0 && bool(state["strips"][0]["micFxBlocked"]);
    label(g, mic, blocked ? u8("Микрофон заглушён") : enabled ? state["outputs"][3].toString() : u8("Настроить выход"), 13, blocked ? red : dim, false,
          Justification::centredLeft);
    masterEdge = Box(side.getX() - 3, side.getY(), 8, side.getHeight());
    box(g, masterEdge.withSizeKeepingCentre(3, 34), mutedTxt, 1.5f);
}

bool beginMasterDrag(const MouseEvent &e) {
    if (inPanel || modal || appearanceOpen || channelPopup >= 0 || !e.mods.isLeftButtonDown())
        return false;
    masterDrag = masterEdge.contains(e.getPosition()) ? 2 : masterGrip.contains(e.getPosition()) ? 1 : 0;
    masterOrigin = masterBounds;
    return masterDrag != 0;
}
bool moveMaster(const MouseEvent &e) {
    if (!masterDrag)
        return false;
    int x = e.getDistanceFromDragStartX(), y = e.getDistanceFromDragStartY();
    if (masterDrag == 1) {
        if (std::abs(x) + std::abs(y) < 3)
            return true;
        look.masterMode = 1;
        floatX = masterOrigin.getX() - masterArea.getX() + x;
        floatY = masterOrigin.getY() - masterArea.getY() + y;
    } else {
        int limit = floatingBox.isEmpty() ? masterArea.getWidth() - state["strips"].size() * 112
                                          : masterOrigin.getRight() - masterArea.getX() - 5;
        look.masterWidth = jlimit(227, jmax(227, jmin(440, limit)), masterOrigin.getWidth() - x);
        if (!floatingBox.isEmpty())
            floatX = masterOrigin.getRight() - masterArea.getX() - look.masterWidth;
    }
    rebuild();
    return true;
}

void channelSettings(Graphics &g, int i) {
    const auto ch = state["strips"][i];
    const bool mic = (i == 0);
    auto area = getLocalBounds().withSizeKeepingCentre(370, mic ? 352 : 236);
    g.fillAll(Col(0xa0090a0d));
    hit(getLocalBounds(), "channelClose");
    box(g, area, face, 6, separator);
    hit(area, "block");
    auto head = area.removeFromTop(48);
    g.setColour(stripAccents[i % 9]);
    g.fillRect(head.withHeight(3));
    icon(g, detectStripIcon(ch, i), head.removeFromLeft(45).withSizeKeepingCentre(18, 18),
         stripAccents[i % 9].brighter(.45f));
    auto x = head.removeFromRight(44);
    icon(g, "x", x.withSizeKeepingCentre(16, 16), dim);
    hit(x, "channelClose");
    label(g, head, ch["name"].toString(), 17, ink, true, Justification::centredLeft);
    area = area.reduced(14, 5);
    auto row = [&](String title, String cmd, bool toggle = false, bool enabled = false, Col col = ink) {
        auto slot = area.removeFromTop(42).reduced(0, 3);
        box(g, slot, deck, 3);
        hit(slot, cmd, i);
        if (toggle)
            drawToggleSwitch(g, slot.removeFromRight(56).withSizeKeepingCentre(34, 20), enabled, blue);
        else
            icon(g, "chevronRight", slot.removeFromRight(32).withSizeKeepingCentre(14, 14), dim);
        label(g, slot.withTrimmedLeft(12), title, 15, col, false, Justification::centredLeft);
    };
    row(u8("Переименовать"), "strip_rename");
    row(mic ? u8("Аудиовход и выходы") : u8("Программы и устройства"), "source");
    if (mic) {
        row(u8("Прямой мониторинг"), "direct", true, ch["direct"]);
        row(u8("Мониторинг с эффектами"), "wet", true, ch["wet"]);
        row("High Pass", "hpf", true, ch["hpf"]);
        row(u8("Инверсия фазы"), "phase", true, ch["phaseInvert"]);
        auto gain = area.removeFromTop(40);
        label(g, gain.removeFromLeft(62), "Gain", 15, ink, true);
        SliderWidget f;
        f.cmd = "gain";
        f.key = "gain";
        f.kind = SliderWidget::DspSlider;
        f.labelBounds = gain.removeFromRight(74);
        f.hitBounds = gain;
        f.trackBounds = gain.reduced(10, 0);
        f.repaintBounds = gain.getUnion(f.labelBounds);
        f.lo = -24;
        f.hi = 36;
        f.step = .5;
        f.unit = " dB";
        f.signedPlus = true;
        f.decimals = 1;
        f.value = double(ch["gain"]);
        f.labelFontPx = 14;
        sliders.push_back(f);
    } else {
        row(u8("Моно"), "mono", true, ch["mono"]);
        if (state["strips"].size() > 2)
            row(u8("Удалить канал"), "rm_strip", false, false, hot);
    }
}

bool surfaceAction(const Action &a) {
    if (a.name == "block")
        return true;
    if (a.name == "appearance")
        appearanceOpen = true;
    else if (a.name == "channelPopup")
        channelPopup = a.i;
    else if (a.name == "channelClose")
        channelPopup = -1;
    else if (a.name == "showMaster" || a.name == "hideMaster" || a.name == "pinMaster") {
        if (a.name == "hideMaster")
            look.masterMode = 2;
        else if (a.name == "showMaster")
            look.masterMode = roomForMaster ? 0 : 1;
        else
            look.masterMode = look.masterMode == 1 ? 0 : 1;
        floatX = -1;
        floatY = 6;
        saveLook();
    } else {
        if (channelPopup >= 0 && (a.name == "source" || a.name == "rm_strip" || a.name == "strip_rename"))
            channelPopup = -1;
        return false;
    }
    rebuild();
    return true;
}

void drawWorkspace(Graphics &g, int w, int h) {
    masterGrip = masterEdge = masterBounds = floatingBox = {};
    const int count = state["strips"].size();
    if (!count) {
        g.fillAll(bg);
        label(g, getLocalBounds(), u8("Запуск Sonata…"), 20);
        return;
    }
    bool bottom = look.bottom || w < 988;
    int available = w - (bottom ? 0 : 82);
    int dockSpace = available - count * 112;
    roomForMaster = dockSpace >= 227;
    bool dock = look.masterMode == 0 && roomForMaster;
    bool floating = look.masterMode == 1;
    const bool choices = state["choices"];
    const bool isMidi = !choices && page == "Midi" && state["midiView"].isObject();
    const bool isFx = !choices && ((page == "Dsp" && state["dspView"].isObject()) ||
                                   (page == "Plugins" && state["vstView"].isObject()));
    auto area = chrome(g, w, h, dock || floating, bottom);
    if (inPanel && !isMidi && !isFx) {
        auto panelArea = area.reduced(6);
        box(g, panelArea, lower, 6, separator);
        if (!choices && page == "Sources" && state["srcView"].isObject())
            drawSourcesPage(g, panelArea);
        else if (!choices && page == "Apps" && state["appsView"].isObject())
            drawAppsPage(g, panelArea);
        else if (!choices && page == "Echo" && state["echoView"].isObject())
            drawEchoPage(g, panelArea);
        else
            panel(g, panelArea);
        return;
    }
    auto matrix = area.removeFromBottom(jlimit(150, 196, roundToInt(h * .205f)));
    masterArea = area;
    int width = look.masterWidth ? look.masterWidth : jlimit(228, 254, roundToInt(available * .188f));
    Box side;
    if (dock)
        side = area.removeFromRight(jmin(width, dockSpace));
    g.setColour(separator);
    g.fillRect(area);
    bool soloed = false;
    for (int i = 0; i < count; ++i)
        soloed |= bool(state["strips"][i]["solo"]);
    for (int i = 0; i < count; ++i) {
        auto strip = area.withLeft(area.getX() + area.getWidth() * i / count)
                         .withRight(area.getX() + area.getWidth() * (i + 1) / count);
        drawStrip(g, strip, i, soloed);
    }
    routing(g, matrix, side.getWidth(), count);
    if (floating) {
        const int hi = jmin(582, masterArea.getHeight() - 10);
        int dx = jlimit(5, masterArea.getWidth() - width - 5,
                        floatX < 0 ? masterArea.getWidth() - width - 5 : floatX);
        int dy = jlimit(5, masterArea.getHeight() - hi - 5, floatY);
        side = Box(masterArea.getX() + dx, masterArea.getY() + dy, width, hi);
    }
    if (floating || dock)
        masterPanel(g, side, floating);
    if (channelPopup >= count)
        channelPopup = -1;
    if (isMidi || isFx || appearanceOpen || channelPopup >= 0 || modal) {
        updateMeters(true);
        for (auto &m : meters) {
            Graphics::ScopedSaveState save(g);
            if (m.stripIndex >= 0 && !floatingBox.isEmpty())
                g.excludeClipRegion(floatingBox);
            drawSegmentedMeter(g, m);
        }
        for (auto &s : sliders) {
            Graphics::ScopedSaveState save(g);
            if (s.cmd == "fader" && !floatingBox.isEmpty())
                g.excludeClipRegion(floatingBox);
            drawSliderDynamic(g, s);
        }
        statusBounds = {};
        actions.clear();
        sliders.clear();
        meters.clear();
        grMeters.clear();
        floatingBox = masterGrip = masterEdge = {};
        if (isMidi)
            drawMidiPage(g, getLocalBounds());
        else if (isFx)
            drawSonataFx(g, getLocalBounds());
        else if (appearanceOpen)
            drawAppearance(g, getLocalBounds());
        else if (channelPopup >= 0)
            channelSettings(g, channelPopup);
    }
}
