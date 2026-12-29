// Sonata effects window. Rows use the same persistent keys as the audio engine.
enum FxSection {
    FxInput = -1,
    FxLibrary = -2,
    FxPlugins = -3,
    FxPaths = -4,
    FxHpf = 0,
    FxGate,
    FxEq,
    FxDeess,
    FxComp,
    FxLimit,
    FxEnd
};
struct FxKnob {
    const char *key, *name;
    double lo, hi, step, def;
    const char *unit;
    int decimals;
    bool logScale = false;
};
struct FxStage {
    const char *name, *key;
    std::vector<FxKnob> knobs;
};
static const FxStage &fxStage(int i) {
    static const FxStage stages[] = {
        {"Input", "", {{"gain_db", "Gain", -24, 36, .5, 0, " dB", 1}}},
        {"High Pass", "hpf_enabled", {{"hpf_freq", "Cutoff", 20, 260, 1, 80, " Hz", 0, true}}},
        {"Noise Gate",
         "gate_enabled",
         {{"gate_threshold_db", "Threshold", -75, -5, 1, -42, " dB", 0},
          {"gate_range_db", "Range", -80, 0, 1, -45, " dB", 0},
          {"gate_attack_ms", "Attack", .1, 50, .1, 2, " ms", 1, true},
          {"gate_hold_ms", "Hold", 0, 400, 5, 60, " ms", 0},
          {"gate_release_ms", "Release", 10, 600, 5, 140, " ms", 0, true}}},
        {"EQ",
         "eq_enabled",
         {{"eq_low_db", "Low", -15, 15, .5, 0, " dB", 1},
          {"eq_low_freq", "Low Hz", 40, 260, 1, 100, " Hz", 0, true},
          {"eq_mid_db", "Mid", -15, 15, .5, 0, " dB", 1},
          {"eq_mid_freq", "Mid Hz", 250, 5500, 10, 1200, " Hz", 0, true},
          {"eq_mid_q", "Mid Q", .2, 6, .1, 1, "", 1},
          {"eq_high_db", "High", -15, 15, .5, 0, " dB", 1},
          {"eq_high_freq", "High Hz", 3000, 18000, 50, 7500, " Hz", 0, true}}},
        {"De-Esser",
         "deess_enabled",
         {{"deess_threshold_db", "Threshold", -65, 0, 1, -24, " dB", 0},
          {"deess_max_db", "Max cut", 0, 24, .5, 9, " dB", 1},
          {"deess_freq", "Frequency", 2500, 14000, 50, 6500, " Hz", 0, true}}},
        {"Compressor",
         "comp_enabled",
         {{"comp_threshold_db", "Threshold", -60, 0, .5, -18, " dB", 1},
          {"comp_ratio", "Ratio", 1, 20, .1, 3.5, ":1", 1, true},
          {"comp_attack_ms", "Attack", .1, 100, .1, 8, " ms", 1, true},
          {"comp_release_ms", "Release", 10, 1000, 5, 100, " ms", 0, true},
          {"comp_makeup_db", "Makeup", -12, 24, .5, 0, " dB", 1}}},
        {"Limiter",
         "limit_enabled",
         {{"limit_ceiling_db", "Ceiling", -18, 0, .1, -1, " dB", 1},
          {"limit_release_ms", "Release", 5, 500, 5, 60, " ms", 0, true}}}};
    return stages[i + 1];
}
const Col fxGreen{0xff60d4bc}, fxHint{0xffb5bbc0}, fxLine{0xff191a1b};
String fxTarget;
int fxSelection = FxLibrary, fxTop = 0, fxPointIndex = -1;
unsigned fxPresent = 0;
struct FxRow {
    String key;
    int stage, slot;
    Box bounds;
};
std::vector<FxRow> fxRows;
Box fxList;
int fxPageSize = 0;
std::optional<Action> fxPress;
int fxDestination = -1;
bool fxDragging = false;

int fxRowAt(Point<int> pos) const {
    if (modal || (page != "Dsp" && page != "Plugins") || !fxList.contains(pos))
        return -1;
    for (int i = fxTop; i < jmin(int(fxRows.size()), fxTop + fxPageSize); ++i)
        if (fxRows[i].bounds.expanded(0, 2).contains(pos))
            return i;
    return -1;
}
void moveFx(int from, int to) {
    if (from == to || !isPositiveAndBelow(from, int(fxRows.size())) ||
        !isPositiveAndBelow(to, int(fxRows.size())))
        return;
    fxTop = jlimit(jmax(0, to - fxPageSize + 1), to, fxTop);
    sendAction({{}, "fx_move", 0, 0, fxRows[from].key, fxRows[to].key});
}
void dragFx(Point<int> pos) {
    fxDragging = true;
    fxDestination = fxRowAt(pos);
    setMouseCursor(MouseCursor::DraggingHandCursor);
    repaint(fxList.expanded(3));
}
void releaseFx(Point<int> pos) {
    auto press = *fxPress;
    fxPress.reset();
    const bool moved = fxDragging;
    fxDragging = false;
    setMouseCursor(MouseCursor::NormalCursor);
    repaint(fxList.expanded(3));
    if (modal || (page != "Dsp" && page != "Plugins"))
        return;
    if (!moved && press.bounds.contains(pos))
        sendAction(press);
    else if (moved)
        moveFx(press.t, fxRowAt(pos));
}
void drawFxDrag(Graphics &g) const {
    if (!fxPress || !fxDragging || fxDestination < 0 || fxDestination == fxPress->t ||
        fxDestination >= int(fxRows.size()))
        return;
    const auto row = fxRows[fxDestination].bounds;
    const int y = fxDestination < fxPress->t ? row.getY() - 3 : row.getBottom() + 1;
    g.setColour(fxGreen);
    g.fillRoundedRectangle(float(row.getX()), float(y), float(row.getWidth()), 3.f, 1.5f);
}
bool fxAction(const Action &a) {
    if (a.name == "dsp" || a.name == "fx" || a.name == "master_fx" ||
        (a.name == "accept" && page == "Dsp" && state["confirm"].isString())) {
        fxTarget.clear();
        return false;
    }
    if (!a.name.startsWith("rack_"))
        return false;
    if (a.name == "rack_move") {
        moveFx(a.i, a.t);
        return true;
    } else if (a.name == "rack_page") {
        fxTop = jmax(0, fxTop + a.i);
    } else if (a.name == "rack_reset") {
        const auto idx = fxSelection;
        if (idx >= FxInput && idx < FxEnd)
            for (const auto &k : fxStage(idx).knobs)
                sendDspXy(k.key, k.def);
    } else if (a.name == "rack_drop") {
        const int idx = a.i;
        fxPresent &= ~(1u << idx);
        fxSelection = FxLibrary;
        if (bool(state["dspView"]["params"][Identifier(fxStage(idx).key)])) {
            sendAction({{}, "dsp_toggle", 0, 0, {}, fxStage(idx).key});
            return true;
        }
    } else {
        const int idx = a.i;
        fxSelection = idx;
        offset = 0;
        if (idx == FxPlugins) {
            filter.clear();
            search.clear();
        }
        if (idx >= 0 && a.name == "rack_add") {
            fxPresent |= (1u << idx);
            fxTop = 0;
            if (!bool(state["dspView"]["params"][Identifier(fxStage(idx).key)])) {
                sendAction({{}, "dsp_toggle", 0, 0, {}, fxStage(idx).key});
                return true;
            }
        }
    }
    rebuild();
    return true;
}

Box fxPlot() const {
    return compCurveBounds.reduced(19, 12).withTrimmedLeft(19).withTrimmedBottom(12);
}
double fxFloor() const {
    return fxSelection == FxGate || fxSelection == FxDeess ? -80.0 : -60.0;
}
double fxOutput(const var &p, double x) const {
    if (fxSelection == FxInput)
        return x + double(p["gain_db"]);
    if (fxSelection == FxGate)
        return x < double(p["gate_threshold_db"]) ? x + double(p["gate_range_db"]) : x;
    if (fxSelection == FxLimit)
        return jmin(x, double(p["limit_ceiling_db"]));
    if (fxSelection == FxDeess)
        return x -
               jlimit(0., jmax(0., double(p["deess_max_db"])), .65 * (x - double(p["deess_threshold_db"])));
    const auto d = x - double(p["comp_threshold_db"]);
    const auto gain = 1. / jmax(1., double(p["comp_ratio"])) - 1.;
    const auto gr = d <= -3. ? 0. : (d < 3. ? gain * (d + 3.) * (d + 3.) / 12. : gain * d);
    return x + gr + double(p["comp_makeup_db"]);
}
Point<float> fxPlotPoint(double x, double y) const {
    auto plot = fxPlot();
    auto norm = [this](double v) { return float(jlimit(0., 1., 1. - v / fxFloor())); };
    return {plot.getX() + norm(x) * plot.getWidth(), plot.getBottom() - norm(y) * plot.getHeight()};
}
Point<float> fxThreshold(const var &p) const {
    const auto t = double(p[Identifier(fxStage(fxSelection).knobs.front().key)]);
    return fxPlotPoint(t, fxOutput(p, t));
}
bool fxPointDown(Point<int> mouse) {
    fxPointIndex = -1;
    if (!compCurveActive || modal || page != "Dsp" || fxSelection < 0 ||
        mouse.toFloat().getDistanceFrom(fxThreshold(state["dspView"]["params"])) > 13.f)
        return false;
    const auto &param = fxStage(fxSelection).knobs.front();
    for (int i = 0; i < (int)sliders.size(); ++i)
        if (sliders[i].param == param.key) {
            fxPointIndex = i;
            return true;
        }
    return false;
}
bool fxPointDrag(Point<int> mouse) {
    if (!compCurveActive || fxPointIndex < 0 || modal || page != "Dsp")
        return false;
    const auto plot = fxPlot();
    updateSliderIndex(fxPointIndex, fxFloor() * (plot.getRight() - mouse.x) / jmax(1, plot.getWidth()));
    return true;
}
void drawCompCurveDynamic(Graphics &g) const {
    auto p = state["dspView"]["params"];
    if (!p.isObject() || !compCurveActive || fxSelection < FxInput)
        return;
    const auto plot = fxPlot();
    const auto frame = compCurveBounds;
    box(g, frame, Col(0xff1a1d1f), 4, fxLine);
    for (int i = 0; i <= 5; ++i) {
        double v = fxFloor() * (5 - i) / 5.;
        int x = roundToInt(fxPlotPoint(v, v).x);
        g.setColour(Col(0xff34383a));
        g.drawVerticalLine(x, float(plot.getY()), float(plot.getBottom()));
        monoLabel(g, {x - 16, plot.getBottom() + 4, 32, 14}, String(roundToInt(v)), 12, fxHint);
    }
    for (int i = 0; i <= 4; ++i) {
        double v = fxFloor() * i / 4.;
        int y = roundToInt(fxPlotPoint(v, v).y);
        g.setColour(Col(0xff34383a));
        g.drawHorizontalLine(y, float(plot.getX()), float(plot.getRight()));
        monoLabel(g, {frame.getX() + 3, y - 7, 26, 14}, String(roundToInt(v)), 12, fxHint, false,
                  Justification::centredRight);
    }
    const float dashes[] = {4, 4};
    g.setColour(Col(0xff787e81));
    g.drawDashedLine(Line<float>(plot.toFloat().getBottomLeft(), plot.toFloat().getTopRight()), dashes, 2);
    Path curve;
    for (int i = 0; i <= 300; ++i) {
        auto db = fxFloor() * (300 - i) / 300.;
        auto point = fxPlotPoint(db, fxOutput(p, db));
        if (i == 0)
            curve.startNewSubPath(point);
        else
            curve.lineTo(point);
    }
    const bool active =
        !bool(p["bypass_all"]) && (fxSelection == FxInput || bool(p[Identifier(fxStage(fxSelection).key)]));
    const auto col = active ? fxGreen : dim;
    g.setColour(col);
    g.strokePath(curve, PathStrokeType(2.f, PathStrokeType::curved));
    curve.lineTo(plot.toFloat().getBottomRight());
    curve.lineTo(plot.toFloat().getBottomLeft());
    curve.closeSubPath();
    g.setGradientFill(ColourGradient(col.withAlpha(.26f), 0.f, float(plot.getY()), col.withAlpha(.02f), 0.f,
                                     float(plot.getBottom()), false));
    g.fillPath(curve);
    if (fxSelection != FxInput) {
        const auto point = fxThreshold(p);
        g.setColour(col.withAlpha(.42f));
        g.drawDashedLine(Line<float>(point, {point.x, float(plot.getBottom())}), dashes, 2);
        g.setColour(col.withAlpha(.12f));
        g.fillEllipse(point.x - 11, point.y - 11, 22.f, 22.f);
        g.setColour(fxLine);
        g.fillEllipse(point.x - 5, point.y - 5, 10.f, 10.f);
        g.setColour(col);
        g.drawEllipse(point.x - 5, point.y - 5, 10.f, 10.f, 2.f);
    }
}

void fxKnob(Graphics &g, Box cell, const FxKnob &k, const var &params, bool active) {
    const int fontW = cell.getWidth();
    const int size = jlimit(30, 71, jmin(fontW - 13, cell.getHeight() - 50));
    auto dial = cell.withSizeKeepingCentre(size, size);
    auto val = cell.withSizeKeepingCentre(jmin(84, fontW - 4), 22).withY(dial.getBottom() + 8);
    label(g, cell.withHeight(19).withY(dial.getY() - 26), k.name, fontW < 85 ? 13.f : 14.f, ink, true);
    box(g, val, Col(0xff1d2022), 3);
    g.setColour(Col(0xff73777a));
    for (int i = 0; i <= 20; ++i) {
        auto a = MathConstants<float>::pi * (1.25f + 1.5f * i / 20.f);
        const float r = size * .5f + 2.f;
        const auto v = Point<float>(std::sin(a), -std::cos(a));
        auto pos = dial.getCentre().toFloat();
        g.drawLine(Line<float>(pos + v * r, pos + v * (r + 2.f)));
    }
    SliderWidget sw;
    sw.key = String("dsp:") + k.key;
    sw.kind = SliderWidget::RotaryKnob;
    sw.hitBounds = cell;
    sw.trackBounds = dial;
    sw.labelBounds = val;
    sw.repaintBounds = dial.expanded(5).getUnion(val.expanded(1));
    sw.cmd = "dsp_slide";
    sw.param = k.key;
    sw.shortLabel = k.name;
    sw.lo = k.lo;
    sw.hi = k.hi;
    sw.step = k.step;
    sw.defaultVal = k.def;
    sw.value = double(params[Identifier(k.key)]);
    sw.unit = k.unit;
    sw.decimals = k.decimals;
    sw.signedPlus = k.hi > 0 && k.lo < 0;
    sw.bipolar = sw.signedPlus;
    sw.logarithmic = k.logScale;
    sw.enabled = true;
    sw.colour = active ? fxGreen : dim;
    sw.labelFontPx = fontW < 78 ? 12.f : 14.f;
    sliders.push_back(sw);
}
void fxEditor(Graphics &g, Box area, const var &dv) {
    const auto params = dv["params"];
    const auto &stage = fxStage(fxSelection);
    auto head = area.removeFromTop(50);
    auto centre = head.reduced(15, 9);
    auto reset = centre.removeFromRight(76);
    icon(g, "refresh", reset.removeFromLeft(19), fxHint);
    label(g, reset, "Reset", 14.f, fxHint);
    hit(reset.expanded(9, 0).translated(-9, 0), "rack_reset");
    label(g, centre.removeFromLeft(116), stage.name, 18.f, ink, true, Justification::centredLeft);
    const bool active =
        !bool(params["bypass_all"]) && (fxSelection == FxInput || bool(params[Identifier(stage.key)]));
    if (fxSelection == FxInput) {
        button(g, centre.removeFromLeft(80).reduced(3, 0), "Mono", "dsp_toggle", 0, 0,
               bool(params["mono"]) ? fxGreen : Col(), {}, {}, "mono", 13);
        button(g, centre.removeFromLeft(88).reduced(3, 0), u8("Ø Phase"), "dsp_toggle", 0, 0,
               bool(params["phase_invert"]) ? fxGreen : Col(), {}, {}, "phase_invert", 13);
    } else {
        label(g, centre, active ? u8("Встроенный") : String("Bypass"), 13.f, active ? fxHint : gold, false,
              Justification::centredLeft);
    }
    g.setColour(fxLine);
    g.fillRect(area.removeFromTop(1));
    area.reduce(15, 12);
    auto controls = area.removeFromBottom(jmin(147, area.getHeight() / 2 - 6));
    area.removeFromBottom(6);
    if (fxSelection == FxEq || fxSelection == FxHpf) {
        eqGraph.active = true;
        eqGraph.fullBounds = area;
        eqGraph.plotBounds = area.reduced(15, 13).withTrimmedLeft(16).withTrimmedBottom(8);
    } else {
        auto target = dv["target"].toString();
        if (fxSelection == FxGate) {
            auto indicator = area.removeFromBottom(24);
            auto led = indicator.removeFromLeft(16).withSizeKeepingCentre(12, 12);
            grMeters.push_back({led, {}, target, GrMeter::GateLed, false, -1.f, 0.f});
            label(g, indicator.withTrimmedLeft(5), "Gate open", 12.5f, fxHint, false,
                  Justification::centredLeft);
        } else if (fxSelection != FxInput) {
            auto indicator = area.removeFromBottom(25);
            label(g, indicator.removeFromLeft(92), "Gain reduction", 12.5f, fxHint, false,
                  Justification::centredLeft);
            label(g, indicator.removeFromRight(18), "dB", 12.f, fxHint);
            auto text = indicator.removeFromRight(40);
            auto bar = indicator.withSizeKeepingCentre(indicator.getWidth(), 6);
            box(g, bar, Col(0xff151719), 3);
            auto kind = fxSelection == FxComp    ? GrMeter::CompGr
                        : fxSelection == FxDeess ? GrMeter::DeessGr
                                                 : GrMeter::LimitGr;
            grMeters.push_back({bar, text, target, kind, false, -1.f, 0.f});
        }
        compCurveActive = true;
        compCurveBounds = area;
    }
    const int count = int(stage.knobs.size());
    for (int i = 0; i < count; ++i) {
        const int start = controls.getX() + i * controls.getWidth() / count;
        const int end = controls.getX() + (i + 1) * controls.getWidth() / count;
        fxKnob(g, {start, controls.getY(), end - start, controls.getHeight()}, stage.knobs[i], params,
               active);
    }
}

void fxCatalogue(Graphics &g, Box area, const var &view, bool onlyVst, bool isMaster) {
    auto tabs = area.removeFromTop(50).reduced(12, 9);
    if (onlyVst) {
        button(g, tabs.removeFromLeft(117), u8("‹  DSP"), "row", 0);
    } else {
        button(g, tabs.removeFromLeft(119), u8("Встроенные"), "rack_select", FxLibrary, 0,
               fxSelection == FxLibrary ? fxGreen : Col(), {}, {}, {}, 13);
    }
    if (!isMaster) {
        tabs.removeFromLeft(5);
        button(g, tabs.removeFromLeft(85), "VST3", "rack_select", FxPlugins, 0,
               fxSelection == FxPlugins ? fxGreen : Col(), "plugin", {}, {}, 13);
        button(g, tabs.removeFromRight(98), u8("Папки"), "rack_select", FxPaths, 0,
               fxSelection == FxPaths ? fxGreen : Col(), "folder", {}, {}, 13);
    }
    g.setColour(fxLine);
    g.fillRect(area.removeFromTop(1));
    area.reduce(14, 8);
    if (fxSelection == FxLibrary) {
        const int rh = jmin(56, area.getHeight() / FxEnd);
        for (int i = 0; i < FxEnd; ++i) {
            auto row = area.removeFromTop(rh);
            const bool present = (fxPresent & (1u << i)) != 0;
            g.setColour(Col(0xff383a3d));
            g.fillRect(row.removeFromBottom(1));
            auto line = row.reduced(8, 0);
            icon(g, present ? "check" : "plus", line.removeFromRight(20), present ? fxHint : fxGreen);
            icon(g, "fx", line.removeFromLeft(18), fxHint);
            label(g, line.withTrimmedLeft(14), fxStage(i).name, 15, ink, true, Justification::centredLeft);
            if (present)
                label(g, line.withTrimmedRight(15), u8("В цепочке"), 13, fxHint, false,
                      Justification::centredRight);
            hit(row, present ? "rack_select" : "rack_add", i);
        }
        return;
    }
    const auto paths = view[onlyVst ? "paths" : "vstPaths"];
    const auto catalog = view[onlyVst ? "catalog" : "vstCatalog"];
    const auto scan = view[onlyVst ? "scan" : "vstScan"];
    const bool folders = fxSelection == FxPaths;
    std::vector<int> matches;
    if (folders) {
        auto bar = area.removeFromTop(40).reduced(0, 4);
        button(g, bar.removeFromLeft(133), u8("Папка"), "vst_folder", 0, 0, fxGreen, "plus");
        bar.removeFromLeft(6);
        button(g, bar.removeFromLeft(130), u8("Ввести путь"), "vst_add_path");
        for (int i = 0; i < paths.size(); ++i)
            matches.push_back(i);
    } else {
        auto bar = area.removeFromTop(40).reduced(0, 4);
        button(g, bar.removeFromRight(118), u8("Полный скан"), "vst_rescan");
        bar.removeFromRight(5);
        button(g, bar.removeFromRight(101), u8("Обновить"), "vst_scan", 0, 0, Col(), "refresh");
        search.setBounds(bar.withTrimmedRight(8));
        search.setVisible(!modal);
        if (bool(scan["scanning"]))
            label(g, area.removeFromTop(25),
                  u8("Сканирование · ") + String(int(scan["done"])) + "/" + String(int(scan["total"])), 13.f,
                  fxGreen);
        for (int i = 0; i < catalog.size(); ++i)
            if (filter.isEmpty() || catalog[i]["name"].toString().containsIgnoreCase(filter) ||
                catalog[i]["vendor"].toString().containsIgnoreCase(filter) ||
                catalog[i]["path"].toString().containsIgnoreCase(filter))
                matches.push_back(i);
    }
    const int visible = jmax(1, area.getHeight() / 46);
    maxOffset = jmax(0, int(matches.size()) - visible);
    offset = jlimit(0, maxOffset, offset);
    scrollStep = 3;
    if (matches.empty())
        label(g, area,
              folders ? u8("Нет дополнительных папок")
                      : (filter.isEmpty() ? u8("Нажмите «Обновить» для поиска VST3") : u8("Нет совпадений")),
              14, fxHint);
    if (maxOffset)
        drawScrollbar(g, area.removeFromRight(6), offset, visible, int(matches.size()));
    for (int n = 0; n < visible && offset + n < int(matches.size()); ++n) {
        const int i = matches[offset + n];
        auto row = area.removeFromTop(46);
        g.setColour(Col(0xff383a3d));
        g.fillRect(row.removeFromBottom(1));
        auto text = row.reduced(6, 2);
        icon(g, folders ? "x" : "plus", text.removeFromRight(24).withSizeKeepingCentre(18, 18),
             folders ? dim : fxGreen);
        if (folders) {
            label(g, text, paths[i].toString(), 13.f, ink, false, Justification::centredLeft);
            hit(row.withWidth(30).withX(row.getRight() - 30), "vst_rm_path", i);
        } else {
            const auto pl = catalog[i];
            label(g, text.removeFromTop(22), pl["name"].toString(), 14.f, ink, true,
                  Justification::centredLeft);
            label(g, text, pl["vendor"].toString(), 12.5f, fxHint, false, Justification::centredLeft);
            hit(row, "vst_add", 0, 0, pl["cid_hex"].toString());
        }
    }
}

void drawSonataFx(Graphics &g, Box bounds) {
    const bool onlyVst = page == "Plugins";
    const auto view = state[onlyVst ? "vstView" : "dspView"];
    const auto target = page + ":" + view["target"].toString();
    const auto loaded = view[onlyVst ? "loaded" : "vstLoaded"];
    const auto params = view["params"];
    const bool isMaster = bool(view["isMaster"]);
    const bool bypass = bool(params["bypass_all"]);
    if (target != fxTarget) {
        fxTarget = target;
        fxPresent = 0;
        fxSelection = onlyVst || loaded.size() > 0 ? FxPlugins : FxLibrary;
        fxTop = 0;
        fxPointIndex = -1;
        for (int i = 0; !onlyVst && i < FxEnd; ++i) {
            if (!bool(params[Identifier(fxStage(i).key)]))
                continue;
            if (!fxPresent)
                fxSelection = i;
            fxPresent |= 1u << i;
        }
    }
    if (fxSelection != FxPlugins)
        search.setVisible(false);
    maxOffset = 0;
    fxRows.clear();
    int nativeCount = 0;
    auto order = params["fx_order"];
    for (int n = 0; n < order.size(); ++n) {
        auto key = order[n].toString();
        for (int i = 0; i < FxEnd; ++i)
            if ((fxPresent & (1u << i)) && key == fxStage(i).key) {
                fxRows.push_back({key, i, -1});
                ++nativeCount;
            }
        for (int i = 0; i < loaded.size(); ++i)
            if (key == loaded[i]["slot_id"].toString())
                fxRows.push_back({key, -1, i});
    }
    const int count = int(fxRows.size());
    g.fillAll(Col(0xa5090a0d));
    auto win =
        bounds.withSizeKeepingCentre(jmin(862, bounds.getWidth() - 24), jmin(512, bounds.getHeight() - 24));
    hit(bounds, "back");
    hit(win, "block");
    box(g, win.expanded(2), Col(0x55000000), 9);
    box(g, win, Col(0xff292a2c), 7, Col(0xff121315));
    win.reduce(1, 1);
    auto titleBar = win.removeFromTop(46);
    shine(g, titleBar, Col(0xff38393c), Col(0xff303134), 5, Col(0x0effffff));
    auto close = titleBar.removeFromRight(50);
    icon(g, "x", close.withSizeKeepingCentre(19, 19), fxHint);
    hit(close, "back");
    label(g, titleBar.withTrimmedLeft(16), u8("FX Chain · ") + view["name"].toString(), 16.f, ink, true,
          Justification::centredLeft);
    g.setColour(fxLine);
    g.fillRect(win.removeFromTop(1));
    auto left = win.removeFromLeft(jmin(274, win.getWidth() / 3));
    g.fillRect(win.removeFromLeft(1));
    g.setColour(Col(0xff222325));
    g.fillRect(left);
    auto header = left.removeFromTop(50);
    auto footer = left.removeFromBottom(46);
    g.setColour(Col(0xff2c2d2f));
    g.fillRect(header);
    g.fillRect(footer);
    g.setColour(fxLine);
    g.fillRect(header.removeFromBottom(1));
    g.fillRect(footer.removeFromTop(1));
    header.reduce(10, 9);
    if (!onlyVst) {
        auto add = header.removeFromRight(106);
        box(g, add, fxGreen, 4);
        icon(g, "plus", add.withSizeKeepingCentre(17, 17).translated(-34, 0), fxLine);
        label(g, add.withTrimmedLeft(19), u8("Добавить"), 14.f, fxLine, true);
        hit(add, "rack_select", FxLibrary);
        icon(g, "power", header.withSizeKeepingCentre(16, 16).withX(header.getX() + 4),
             bypass ? dim : fxGreen);
        label(g, header.withTrimmedLeft(27),
              bypass ? String("Bypass DSP") : u8("DSP · ") + String(nativeCount), 13.f,
              bypass ? gold : ink, true, Justification::centredLeft);
        hit(header, "dsp_toggle", 0, 0, {}, "bypass_all");
    } else {
        label(g, header, u8("VST3 · ") + String(loaded.size()), 14.f, ink, true, Justification::centredLeft);
    }
    footer.reduce(8, 8);
    if (!onlyVst) {
        button(g, footer.removeFromLeft(77), "Input", "rack_select", FxInput, 0,
               fxSelection == FxInput ? fxGreen : Col());
        button(g, footer.removeFromRight(103), "Reset DSP", "dsp_reset", 0, 0, Col(), "refresh");
    }
    left.reduce(7, 7);
    int pageSize = jmax(1, left.getHeight() / 47);
    if (count > pageSize) {
        auto nav = left.removeFromBottom(31);
        pageSize = jmax(1, left.getHeight() / 47);
        fxTop = jlimit(0, count - pageSize, fxTop);
        if (fxTop > 0)
            button(g, nav.removeFromLeft(42), u8("‹"), "rack_page", -pageSize);
        if (fxTop + pageSize < count)
            button(g, nav.removeFromRight(42), u8("›"), "rack_page", pageSize);
        monoLabel(g, nav, String(fxTop + 1) + u8("–") + String(fxTop + pageSize) + " / " + String(count), 12,
                  dim);
    } else
        fxTop = 0;
    const int rowHeight = jmin(55, left.getHeight() / jmax(1, jmin(pageSize, count)));
    fxList = left;
    fxPageSize = pageSize;
    if (!count)
        label(g, left, u8("Цепочка пуста"), 14.f, fxHint);
    for (int n = fxTop; n < jmin(count, fxTop + pageSize); ++n) {
        auto &item = fxRows[n];
        const bool vst = item.slot >= 0;
        const int idx = vst ? item.slot : item.stage;
        const auto slot = vst ? loaded[idx] : var{};
        const auto id = slot["slot_id"].toString();
        const auto name = vst ? slot["info"]["name"].toString() : String(fxStage(idx).name);
        const bool on = vst ? !bool(slot["bypassed"]) : bool(params[Identifier(fxStage(idx).key)]);
        const bool current = !vst && idx == fxSelection;
        auto row = left.removeFromTop(rowHeight).withTrimmedBottom(4);
        item.bounds = row;
        box(g, row, current ? Col(0xff314542) : Col(0xff2c2d30), 4);
        if (current) {
            g.setColour(fxGreen);
            g.fillRect(row.withWidth(3));
        }
        auto power = row.removeFromLeft(32);
        auto drop = row.removeFromRight(30);
        if (count > 1) {
            auto arrows = row.removeFromRight(28);
            auto up = arrows.removeFromTop(arrows.getHeight() / 2);
            icon(g, "chevronUp", up.withSizeKeepingCentre(17, 17), n ? fxHint : dim.withAlpha(.3f));
            icon(g, "chevronDown", arrows.withSizeKeepingCentre(17, 17),
                 n + 1 < count ? fxHint : dim.withAlpha(.3f));
            if (n > 0) hit(up, "rack_move", n, n - 1);
            if (n + 1 < count) hit(arrows, "rack_move", n, n + 1);
        }
        icon(g, "power", power.withSizeKeepingCentre(16, 16), on && (!bypass || vst) ? fxGreen : dim);
        icon(g, "trash", drop.withSizeKeepingCentre(15, 15), fxHint);
        auto line = row.reduced(0, 4);
        label(g, line.removeFromTop(20), name, 14, on ? ink : dim, true, Justification::centredLeft);
        label(g, line, String(n + 1).paddedLeft('0', 2) + u8(" · ") +
              (!on ? String("Bypass") : vst ? u8("VST3 · Открыть") : u8("Встроенный")),
              12, fxHint, false, Justification::centredLeft);
        if (vst) {
            hit(power, "vst_toggle", 0, 0, id);
            hit(row, "vst_open", 0, n, id);
            hit(drop, "vst_remove", 0, 0, id);
        } else {
            hit(power, "dsp_toggle", 0, 0, {}, fxStage(idx).key);
            hit(row, "rack_select", idx, n);
            hit(drop, "rack_drop", idx);
        }
    }
    if (fxSelection >= FxInput)
        fxEditor(g, win, view);
    else
        fxCatalogue(g, win, view, onlyVst, isMaster);
}
