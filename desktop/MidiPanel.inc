// Included in Mixer. The two number fields are real keyboard-editable JUCE
// controls. All other actions use the mixer's normal hit testing and dispatcher.
TextEditor midiChannelField, midiNumberField;
String midiEditing, midiWarning;
bool midiOptions = false;
int midiVisibleHeight = 0;

void clearMidiEdit() {
    midiEditing.clear();
    midiWarning.clear();
    midiChannelField.setVisible(false);
    midiNumberField.setVisible(false);
}

void prepareMidiPanel() {
    if (page != "Midi" || bool(state["choices"]) || modal) {
        midiOptions = false;
        midiVisibleHeight = 0;
        if (midiEditing.isNotEmpty())
            clearMidiEdit();
    }
}

bool midiEscape() {
    if (page != "Midi" || bool(state["choices"]) || modal)
        return false;
    if (midiEditing.isNotEmpty())
        clearMidiEdit();
    else if (midiOptions)
        midiOptions = false;
    else if (filter.isNotEmpty()) {
        filter.clear();
        search.setText({}, false);
        offset = 0;
    } else
        return false;
    grabKeyboardFocus();
    rebuild();
    return true;
}

void applyMidiEdit() {
    if (midiEditing.isEmpty() || modal || page != "Midi")
        return;
    auto ch = midiChannelField.getText(), cc = midiNumberField.getText();
    const int channelNo = ch.getIntValue(), ccNo = cc.getIntValue();
    if (channelNo < 1 || channelNo > 16 || cc.isEmpty() || ccNo < 0 || ccNo > 127) {
        midiWarning = u8("CH от 1 до 16, CC от 0 до 127");
        rebuild();
        return;
    }
    const auto to = String("CC ") + String(channelNo) + "/" + String(ccNo);
    if (to == midiEditing) {
        midiEscape();
        return;
    }
    const auto bindings = state["midiView"]["bindings"];
    for (int i = 0; i < bindings.size(); ++i) {
        auto b = bindings[i];
        if (b["key"].toString() == to) {
            midiWarning =
                u8("CC уже занят · ") + b["channelName"].toString() + " / " + b["controlName"].toString();
            rebuild();
            return;
        }
    }
    // Rust also checks the raw map, including any bindings that aren't visible.
    const auto from = midiEditing;
    sendAction({{}, "midi_move", 0, 0, from, to});
    const auto current = state["midiView"]["bindings"];
    for (int i = 0; i < current.size(); ++i) {
        if (current[i]["key"].toString() == from) {
            midiWarning = u8("Этот адрес недоступен. Выберите другой CC.");
            rebuild();
            return;
        }
    }
    clearMidiEdit();
    filter.clear();
    search.setText({}, false);
    grabKeyboardFocus();
    rebuild();
}

bool midiAction(const Action &a) {
    if (page != "Midi" || bool(state["choices"]) || modal)
        return false;
    if (a.name == "mid_options") {
        clearMidiEdit();
        midiOptions = !midiOptions;
        offset = 0;
        rebuild();
    } else if (a.name == "mid_edit") {
        if (midiChannelField.getParentComponent() == nullptr) {
            for (auto *field : {&midiChannelField, &midiNumberField}) {
                addChildComponent(*field);
                field->setTitle(field == &midiChannelField ? u8("Канал MIDI") : u8("Номер CC"));
                field->setColour(TextEditor::backgroundColourId, Col(0xff1d1e20));
                field->setColour(TextEditor::textColourId, ink);
                field->setColour(TextEditor::outlineColourId, Col(0xff575d62));
                field->setColour(TextEditor::focusedOutlineColourId, blue);
                field->setFont(FontOptions("Consolas", 14.f, Font::plain));
                field->setJustification(Justification::centred);
                field->setInputRestrictions(field == &midiChannelField ? 2 : 3, "0123456789");
                field->onReturnKey = [this] { applyMidiEdit(); };
                field->onEscapeKey = [this] { midiEscape(); };
            }
        }
        midiEditing = a.s;
        midiWarning.clear();
        midiChannelField.setText(a.s.substring(3).upToFirstOccurrenceOf("/", false, false), false);
        midiNumberField.setText(a.s.fromFirstOccurrenceOf("/", false, false), false);
        rebuild();
        if (midiNumberField.isShowing()) {
            midiNumberField.grabKeyboardFocus();
            midiNumberField.selectAll();
        }
    } else if (a.name == "mid_apply")
        applyMidiEdit();
    else if (a.name == "mid_cancel")
        midiEscape();
    else
        return false;
    return true;
}

void drawMidiOptions(Graphics &g, Box body, const var &mv, bool canReset) {
    const char *names[]{"Обучать весь ряд", "Относительные CC", "Кнопки без фиксации"};
    const char *descriptions[]{"После назначения переходить к следующему каналу", "Для бесконечных энкодеров",
                               "Переключать при нажатии"};
    const char *keys[]{"series", "relative", "momentary"};
    body = body.reduced(20, 6);
    for (int i = 0; i < 3; ++i) {
        auto row = body.removeFromTop(59);
        auto text = row.withTrimmedRight(56).reduced(0, 10);
        label(g, text.removeFromTop(20), u8(names[i]), 15.f, ink, true, Justification::centredLeft);
        label(g, text, u8(descriptions[i]), 13.5f, Col(0xffb3b8c0), false, Justification::centredLeft);
        drawToggleSwitch(g, row.withWidth(35).withRightX(row.getRight()).withSizeKeepingCentre(35, 20),
                         bool(mv[Identifier(keys[i])]), Col(0xff38bcff));
        g.setColour(lineSoft);
        g.fillRect(row.withY(row.getBottom() - 1).withHeight(1));
        hit(row, "midi_toggle", 0, 0, {}, keys[i]);
    }
    auto reset = body.removeFromLeft(204);
    auto tone = canReset ? Col(0xffff99a9) : mutedTxt;
    icon(g, "trash", reset.withWidth(17).withSizeKeepingCentre(16, 16), tone);
    label(g, reset.withTrimmedLeft(24), u8("Сбросить все назначения"), 14.f, tone, true,
          Justification::centredLeft);
    if (canReset)
        hit(reset, "midi_reset");
}

void drawMidiRow(Graphics &g, Box row, Box clip, const var &binding) {
    const auto key = binding["key"].toString();
    const auto action = binding["controlName"].toString();
    const bool editing = key == midiEditing;
    const bool cc = key.startsWith("CC ") && key.containsChar('/');
    const auto textCol = Col(0xffb6bcc5);
    const int cy = row.getCentreY();
    auto area = row.reduced(10, 0).withTrimmedLeft(6);
    const auto control = int(binding["controlIdx"]);
    const char *symbols[]{"stream", "ears", "mute", "", "streamOff", "earsOff", "music"};
    const auto glyph = area.removeFromLeft(16).withSizeKeepingCentre(16, 16);
    if (control == 3)
        label(g, glyph, "S", 18.f, textCol);
    else
        icon(g, symbols[jlimit(0, 6, control)], glyph, textCol, 1.5f);
    area.removeFromLeft(9);
    const auto end = area.removeFromRight(26).withSizeKeepingCentre(26, 28);
    if (editing) {
        icon(g, "x", end.withSizeKeepingCentre(15, 15), textCol);
        hit(end.getIntersection(clip), "mid_cancel");
        auto apply = area.removeFromRight(26).withSizeKeepingCentre(26, 28);
        box(g, apply, Col(0xff255f52), 4);
        icon(g, "check", apply.withSizeKeepingCentre(16, 16), Col(0xffadfbe6));
        hit(apply.getIntersection(clip), "mid_apply");
        for (auto *field : {&midiNumberField, &midiChannelField}) {
            area.removeFromRight(5);
            auto b = area.removeFromRight(38).withSizeKeepingCentre(38, 28);
            field->setBounds(b);
            field->setVisible(clip.contains(b));
            label(g, area.removeFromRight(22), field == &midiNumberField ? "CC" : "CH", 13.f, textCol);
        }
    } else {
        static const Path unlink = Drawable::parseSVGPath(
            "M12 6l2-2a4.25 4.25 0 0 1 6 6l-2 2M6 12l-2 2a4.25 4.25 0 0 0 6 6l2-2M3 3l18 18");
        g.setColour(Col(0xffa1a8af));
        g.strokePath(unlink, PathStrokeType(1.35f, PathStrokeType::curved, PathStrokeType::rounded),
                     AffineTransform::scale(.67f).translated(end.getCentreX() - 8.f, cy - 8.f));
        hit(end.getIntersection(clip), "midi_unbind", 0, 0, key);
        area.removeFromRight(7);
        auto badge = area.removeFromRight(115).withSizeKeepingCentre(115, 30);
        box(g, badge, Col(0xff232528), 4, Col(0xff202225));
        if (cc) {
            const auto channelNo = key.substring(3).upToFirstOccurrenceOf("/", false, false);
            const auto number = key.fromFirstOccurrenceOf("/", false, false);
            monoLabel(g, badge.withWidth(51), "CH " + channelNo, 13.5f, textCol);
            monoLabel(g, badge.withTrimmedLeft(52), "CC " + number, 14.f, Col(0xff9cdaff), true);
            g.setColour(Col(0xff44484e));
            g.fillRect(badge.getX() + 51, cy - 8, 1, 16);
            hit(badge.getIntersection(clip), "mid_edit", 0, 0, key);
        } else {
            monoLabel(g, badge.reduced(4, 0), key, 14.f, Col(0xffc7bee9), true);
        }
    }
    label(g, area.withTrimmedRight(5), action + (bool(binding["relative"]) ? u8(" ±") : String()), 14.f, ink,
          true, Justification::centredLeft);
}

void drawMidiPage(Graphics &g, Box bounds) {
    const auto mv = state["midiView"];
    const auto bindings = mv["bindings"];
    const auto port = mv["portConfig"].toString(), active = mv["activePort"].toString();
    const int w = jmin(770, bounds.getWidth() - 24);
    const auto hint = Col(0xffb3b8c0);
    constexpr int rowH = 53, headH = 42, gap = 15, topH = 56, toolsH = 67;
    struct Group {
        String name;
        std::vector<int> rows;
        Box layout;
    };
    std::map<int, Group> channels;
    const auto needle = filter.trim();
    int matches = 0;
    bool editingFound = false;
    for (int i = 0; i < bindings.size(); ++i) {
        const auto b = bindings[i];
        const auto key = b["key"].toString(), name = b["channelName"].toString();
        auto text = key + " " + name + " " + b["controlName"].toString();
        if (key.startsWith("CC "))
            text += " CH " + key.substring(3).upToFirstOccurrenceOf("/", false, false) + " CC " +
                    key.fromFirstOccurrenceOf("/", false, false);
        if (needle.isNotEmpty() && !folded(text).contains(folded(needle)))
            continue;
        const int idx = int(b["channelIdx"]);
        channels.try_emplace(idx, Group{name, {}, {}}).first->second.rows.push_back(i);
        editingFound |= key == midiEditing;
        ++matches;
    }
    if (!editingFound && midiEditing.isNotEmpty())
        clearMidiEdit();
    // Pack by actual group height so a seven-control strip can sit next to
    // multiple small groups. Scrolling is in pixels, shared between columns.
    const bool paired = channels.size() > 1 && w >= 700;
    const int columnW = paired ? (w - 36 - gap) / 2 : w - 36;
    int columnY[]{0, 0};
    for (auto &[id, group] : channels) {
        const int col = paired && columnY[1] < columnY[0] ? 1 : 0;
        const int h = headH + int(group.rows.size()) * rowH + 2;
        group.layout = {col * (columnW + gap), columnY[col], columnW, h};
        columnY[col] += h + gap;
    }
    const int listH = jmax(82, jmax(columnY[0], columnY[1]) - gap);
    const int warningH = midiWarning.isEmpty() ? 0 : 26;
    const int maxH = jmin(520, bounds.getHeight() - topH - toolsH - 60 - warningH);
    // Keep the search field stationary while the user types.
    if (needle.isEmpty())
        midiVisibleHeight = jmin(listH, maxH);
    const int visible = jmin(jmax(midiVisibleHeight, listH), maxH);
    const int h = topH + toolsH + (midiOptions ? 236 : visible + 36 + warningH);
    const auto dialog = bounds.withSizeKeepingCentre(w, h);
    // Only the four margins dismiss the sheet. Clicking empty space within
    // the sheet must never pass through to a mixer action.
    auto margins = bounds;
    hit(margins.removeFromTop(dialog.getY() - bounds.getY()), "back");
    hit(margins.removeFromBottom(bounds.getBottom() - dialog.getBottom()), "back");
    hit(margins.removeFromLeft(dialog.getX() - bounds.getX()), "back");
    hit(margins.removeFromRight(bounds.getRight() - dialog.getRight()), "back");
    g.fillAll(Col(0xc208090b));
    box(g, dialog.expanded(1), Col(0xff131416), 7);
    Graphics::ScopedSaveState save(g);
    Path frame;
    frame.addRoundedRectangle(dialog.toFloat(), 6.f);
    g.reduceClipRegion(frame);
    g.fillAll(Col(0xff252628));
    auto body = dialog;
    auto top = body.removeFromTop(topH);
    g.setGradientFill(ColourGradient(Col(0xff38393c), 0.f, float(top.getY()), Col(0xff303134), 0.f,
                                     float(top.getBottom()), false));
    g.fillRect(top);
    top = top.withTrimmedLeft(20).withTrimmedRight(14);
    icon(g, "midi", top.removeFromLeft(17).withSizeKeepingCentre(17, 17), Col(0xff8ed8ff));
    top.removeFromLeft(10);
    label(g, top.removeFromLeft(137), u8("Назначения MIDI"), 17.f, ink, true, Justification::centredLeft);
    auto count =
        top.removeFromLeft(needle.isEmpty() ? 28 : 64).withSizeKeepingCentre(needle.isEmpty() ? 28 : 64, 22);
    box(g, count, Col(0xff232528), 4);
    label(g, count, (needle.isEmpty() ? String() : String(matches) + " / ") + String(bindings.size()), 13.f,
          Col(0xffc5c9d0), true);
    auto close = top.removeFromRight(30).withSizeKeepingCentre(30, 30);
    icon(g, "x", close.withSizeKeepingCentre(17, 17), hint);
    hit(close, "back");
    top.removeFromRight(12);
    const bool showSearch = !midiOptions && !modal && (bindings.size() || filter.isNotEmpty());
    search.setVisible(showSearch);
    if (showSearch) {
        const int fieldW = jmin(210, top.getWidth());
        search.setBounds(top.removeFromRight(fieldW).withSizeKeepingCentre(fieldW, 31));
    }
    auto tools = body.removeFromTop(toolsH);
    g.setColour(Col(0xff2c2d30));
    g.fillRect(tools);
    g.setColour(Col(0xff17181b));
    g.fillRect(tools.withHeight(1));
    g.fillRect(tools.withY(tools.getBottom() - 1).withHeight(1));
    tools = tools.reduced(19, 0);
    auto learn = tools.removeFromRight(116).withSizeKeepingCentre(116, 34);
    box(g, learn, Col(0xff53c3fc), 4, Col(0x33ffffff));
    const Col dark(0xff102332);
    const auto centre = learn.getCentre().translated(-37, 0).toFloat();
    g.setColour(dark);
    g.drawEllipse(centre.x - 6, centre.y - 6, 12, 12, 1.3f);
    g.fillEllipse(centre.x - 1.6f, centre.y - 1.6f, 3.2f, 3.2f);
    for (int d : {-1, 1}) {
        g.drawLine(centre.x + d * 4, centre.y, centre.x + d * 8, centre.y, 1.25f);
        g.drawLine(centre.x, centre.y + d * 4, centre.x, centre.y + d * 8, 1.25f);
    }
    label(g, learn.withTrimmedLeft(18), "MIDI Learn", 14.5f, dark, true);
    hit(learn, "learn");
    tools.removeFromRight(10);
    auto opts = tools.removeFromRight(118).withSizeKeepingCentre(118, 34);
    shine(g, opts, Col(0xff464749), Col(0xff36373a), 4, lineSoft);
    icon(g, midiOptions ? "check" : "gear",
         opts.withTrimmedLeft(11).withWidth(16).withSizeKeepingCentre(16, 16), ink);
    label(g, opts.withTrimmedLeft(20), midiOptions ? u8("Готово") : u8("Параметры"), 14.f, ink, true);
    hit(opts, "mid_options");
    tools.removeFromRight(14);
    const int textWidth = 148 + 6 * jmax(0, jmax(port.length(), active.length()) - 9);
    const int pickerW = jlimit(128, 260, jmin(tools.getWidth() - 116, textWidth));
    auto picker = tools.removeFromLeft(pickerW).withSizeKeepingCentre(pickerW, 34);
    box(g, picker, Col(0xff202124), 4, Col(0xff17181a));
    const auto portTitle = port.isNotEmpty()     ? port
                           : active.isNotEmpty() ? u8("Авто · ") + active
                                                 : u8("Автоматически");
    label(g, picker.reduced(12, 0).withTrimmedRight(13), portTitle, 14.f, ink, true,
          Justification::centredLeft);
    icon(g, "chevronDown", picker.withTrimmedRight(8).removeFromRight(13).withSizeKeepingCentre(13, 13), ink);
    hit(picker, "midi_port");
    bool online = active.isNotEmpty();
    g.setColour(online ? Col(0xff56dcaa) : mutedTxt);
    g.fillEllipse(float(tools.getX() + 11), float(tools.getCentreY() - 3), 7.f, 7.f);
    label(g, tools.withTrimmedLeft(24), online ? u8("Подключён") : u8("Нет связи"), 13.f, Col(0xffc4cbd0),
          false, Justification::centredLeft);
    maxOffset = 0;
    if (midiOptions) {
        drawMidiOptions(g, body, mv, bindings.size() > 0);
        return;
    }
    if (channels.empty()) {
        auto line = body.withSizeKeepingCentre(body.getWidth() - 32, 48);
        label(g, line.removeFromTop(24),
              bindings.size() ? u8("Ничего не найдено") : u8("Пока нет назначений"), 16.f, ink, true);
        label(
            g, line,
            bindings.size()
                ? u8("Попробуйте другое название или номер CC.")
                : u8("Нажмите MIDI Learn, выберите фейдер или кнопку и подвигайте регулятор на контроллере."),
            14.f, hint);
        return;
    }
    if (!midiWarning.isEmpty())
        label(g, body.removeFromBottom(warningH).withTrimmedBottom(5), midiWarning, 14.f, Col(0xfffeb788));
    const auto clip = body.reduced(18);
    maxOffset = jmax(0, listH - visible);
    offset = jlimit(0, maxOffset, offset);
    if (midiEditing.isNotEmpty()) {
        // An edited row may have been partly clipped when its badge was clicked.
        // Ensure that both native text fields are in view, even after resizing.
        for (const auto &[id, group] : channels) {
            int y = group.layout.getY() + headH + 1;
            for (int i : group.rows) {
                if (bindings[i]["key"].toString() == midiEditing)
                    offset = jlimit(y + rowH - visible, y, offset);
                y += rowH;
            }
        }
    }
    scrollStep = rowH;
    if (maxOffset)
        drawScrollbar(g, {body.getRight() - 11, clip.getY(), 5, visible}, offset, visible, listH);
    g.reduceClipRegion(clip);
    for (const auto &[id, group] : channels) {
        auto card = group.layout.translated(clip.getX(), clip.getY() - offset);
        box(g, card, Col(0xff2e3033), 5, Col(0xff191a1c));
        card = card.reduced(1);
        auto head = card.removeFromTop(headH);
        auto color = stripAccents[jlimit(0, 8, id)];
        box(g, head, Col(0xff303236).interpolatedWith(color, .15f), 4);
        g.setColour(color);
        g.fillRect(head.removeFromLeft(4));
        head.removeFromLeft(13);
        auto symbol =
            id >= 0 && id < state["strips"].size() ? detectStripIcon(state["strips"][id], id) : String("pc");
        icon(g, symbol, head.removeFromLeft(17).withSizeKeepingCentre(17, 17),
             color.interpolatedWith(Colours::white, .52f));
        label(g, head.reduced(9, 0), group.name, 15.5f, ink, true, Justification::centredLeft);
        for (int i : group.rows) {
            auto row = card.removeFromTop(rowH);
            g.setColour(Col(0xff222427));
            g.fillRect(row.withHeight(1));
            drawMidiRow(g, row, clip, bindings[i]);
        }
    }
}
