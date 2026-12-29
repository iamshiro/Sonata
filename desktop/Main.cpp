#include <juce_gui_extra/juce_gui_extra.h>
#ifndef SONATA_PREVIEW
#include "Updates.h"
#include <future>
#endif
#include <cmath>
#include <cstring>
#include <juce_gui_basics/juce_gui_basics.h>
#include <map>
#include <optional>
#include <vector>
#ifdef _WIN32
extern "C" {
__declspec(dllimport) void *__stdcall LoadLibraryA(const char *);
__declspec(dllimport) void *__stdcall GetProcAddress(void *, const char *);
__declspec(dllimport) int __stdcall FreeLibrary(void *);
}
#endif
using namespace juce;

extern "C" {
bool sona_probe();
bool sona_valid_profile(const char *);
void *sona_start(intptr_t hwnd, void *context, void (*wake)(void *));
void sona_stop(void *);
void sona_dispatch(void *, const char *, void *, void (*)(void *, const unsigned char *, size_t));
}

namespace {
using Box = Rectangle<int>;
using Col = Colour;

inline String u8(const char *s) { return String::fromUTF8(s); }

// Sonata graphite palette
const Col bg(0xff1f2022), deck(0xff222326), lower(0xff28292b), face(0xff303134), edge(0xff414348),
    lineSoft(0x16ffffff), lineStrong(0x28ffffff), ink(0xfff1f2f4), dim(0xffb3b5b9), mutedTxt(0xff979ba0),
    mint(0xff48d6bf), blue(0xff55b6ff), violet(0xffbf91ff), hot(0xffe87488), red(0xffe64b52),
    gold(0xffecc140), okGreen(0xff34d399);

const Col busColours[]{mint, blue, violet, hot};
const Col stripAccents[]{Col(0xffd65369), Col(0xff338ccc), Col(0xff8864c6), Col(0xff239e86),
                        Col(0xffd07440), Col(0xffb49232), Col(0xffb85b9b), Col(0xff66798d), Col(0xff517e86)};
const char *busNames[]{"personal", "stream", "music", "mic_fx"};
const char *mixFields[]{"personal_level", "stream_level"};
const char *pageKeys[]{"Mixer", "Apps", "Audio", "Midi", "Echo"};
const String pageLabels[]{String::fromUTF8("Микшер"), String::fromUTF8("Программы"),
                          String::fromUTF8("Аудио"), "MIDI", String::fromUTF8("Эхо")};
const char *pageIcons[]{"mixer", "apps", "audio", "midi", "echo"};

void applyDarkTitleBar(void *hwndPtr) {
#ifdef _WIN32
    if (!hwndPtr)
        return;
    using DwmSetFn = long(__stdcall *)(void *, unsigned long, const void *, unsigned long);
    if (auto *mod = LoadLibraryA("dwmapi.dll")) {
        if (auto fn = reinterpret_cast<DwmSetFn>(GetProcAddress(mod, "DwmSetWindowAttribute"))) {
            int dark = 1;
            fn(hwndPtr, 20 /*DWMWA_USE_IMMERSIVE_DARK_MODE*/, &dark, sizeof(dark));
            fn(hwndPtr, 19 /*legacy dark mode*/, &dark, sizeof(dark));
            unsigned long captionCol = 0x0022201f;
            fn(hwndPtr, 35 /*DWMWA_CAPTION_COLOR*/, &captionCol, sizeof(captionCol));
            unsigned long textCol = 0x00f8f3f0; // BGR for #f0f3f8
            fn(hwndPtr, 36 /*DWMWA_TEXT_COLOR*/, &textCol, sizeof(textCol));
        }
        FreeLibrary(mod);
    }
#else
    ignoreUnused(hwndPtr);
#endif
}

void box(Graphics &g, Box b, Col c, float r = 6, Col frame = Colours::transparentBlack, float stroke = 1.f) {
    if (b.isEmpty())
        return;
    g.setColour(c);
    g.fillRoundedRectangle(b.toFloat(), r);
    if (!frame.isTransparent()) {
        g.setColour(frame);
        g.drawRoundedRectangle(b.toFloat().reduced(stroke * .5f), r, stroke);
    }
}
void shine(Graphics &g, Box b, Col a, Col z, float r = 5, Col frame = Colours::transparentBlack) {
    if (b.isEmpty())
        return;
    g.setGradientFill(ColourGradient(a, 0, (float)b.getY(), z, 0, (float)b.getBottom(), false));
    g.fillRoundedRectangle(b.toFloat(), r);
    g.setColour(frame.isTransparent() ? Colours::white.withAlpha(.09f) : frame);
    g.drawRoundedRectangle(b.toFloat().reduced(.5f), r, 1.f);
}
void label(Graphics &g, Box b, const String &text, float px, Col color = ink, bool bold = false,
           int alignment = Justification::centred) {
    if (b.isEmpty())
        return;
    g.setColour(color);
    g.setFont(FontOptions("Segoe UI", px * 1.115f, bold ? Font::bold : Font::plain));
    g.drawText(text, b, Justification(alignment), true);
}
void monoLabel(Graphics &g, Box b, const String &text, float px, Col color = ink, bool bold = false,
               int alignment = Justification::centred) {
    if (b.isEmpty())
        return;
    g.setColour(color);
    g.setFont(FontOptions("Consolas", px, bold ? Font::bold : Font::plain));
    g.drawText(text, b, Justification(alignment), true);
}
void icon(Graphics &g, const String &name, Box b, Col col, float strokeW = 1.65f) {
    static const std::map<String, Path> icons{
#include "Icons.h"
    };
    auto it = icons.find(name);
    if (it == icons.end() || b.isEmpty())
        return;
    auto s = jmin(b.getWidth(), b.getHeight());
    g.setColour(col);
    g.strokePath(
        it->second, PathStrokeType(strokeW, PathStrokeType::curved, PathStrokeType::rounded),
        AffineTransform::scale(s / 24.f).translated(b.getCentreX() - s * .5f, b.getCentreY() - s * .5f));
}
void drawScrollbar(Graphics &g, Box track, int offset, int visible, int total) {
    if (total <= visible || visible <= 0 || track.getHeight() < 20)
        return;
    box(g, track, Col(0xff101218), 3);
    int thumbH = jmax(24, track.getHeight() * visible / total);
    int maxScroll = jmax(1, total - visible);
    int thumbY = track.getY() + (track.getHeight() - thumbH) * offset / maxScroll;
    box(g, {track.getX(), thumbY, track.getWidth(), thumbH}, edge.brighter(.35f), 3);
}

void drawToggleSwitch(Graphics &g, Box b, bool on, Col activeCol = mint) {
    Box pill = b.withSizeKeepingCentre(jmin(44, b.getWidth()), jmin(24, b.getHeight()));
    float r = pill.getHeight() * 0.5f;
    box(g, pill, on ? activeCol.withAlpha(.26f) : Col(0xff12151c), r,
        on ? activeCol.withAlpha(.85f) : lineStrong, 1.25f);
    int d = pill.getHeight() - 6;
    int tx = on ? (pill.getRight() - d - 3) : (pill.getX() + 3);
    int ty = pill.getY() + 3;
    g.setColour(on ? activeCol.interpolatedWith(Colours::white, .35f) : Col(0xff6b7385));
    g.fillEllipse(float(tx), float(ty), float(d), float(d));
}

String formatBusDb(double pct) {
    double x = jlimit(0.0, 1.0, pct / 100.0);
    if (x <= 0.005)
        return u8("-∞ dB");
    double db = 40.0 * std::log10(x);
    if (db > -0.05)
        return "0.0 dB";
    return String(db, 1) + " dB";
}

String folded(String text) {
    // The Windows C locale doesn't always fold Cyrillic characters.
    return text.toLowerCase().replaceCharacters(u8("АБВГДЕЁЖЗИЙКЛМНОПРСТУФХЦЧШЩЪЫЬЭЮЯ"),
                                                 u8("абвгдеёжзийклмнопрстуфхцчшщъыьэюя"));
}
String detectStripIcon(const var &ch, int i) {
    if (i == 0)
        return "mic";
    auto nm = folded(ch["name"].toString());
    if (nm.contains(u8("брауз")) || nm.contains("browser") || nm.contains("chrome") || nm.contains("web"))
        return "web";
    if (nm.contains(u8("муз")) || nm.contains("music") || nm.contains("spot"))
        return "music";
    if (nm.contains(u8("чат")) || nm.contains("chat") || nm.contains("disc") || nm.contains("voice"))
        return "chat";
    if (nm.contains(u8("игр")) || nm.contains("game"))
        return "game";
    if (nm.contains("fx") || nm.contains("sfx"))
        return "fx";
    return "pc";
}

Image decodeBmpDataUrl(const String &url) {
    int comma = url.indexOfChar(',');
    if (comma < 0)
        return {};
    MemoryOutputStream raw;
    if (!Base64::convertFromBase64(raw, url.substring(comma + 1)))
        return {};
    auto sz = raw.getDataSize();
    const auto *d = static_cast<const uint8_t *>(raw.getData());
    if (sz >= 54 && d[0] == 'B' && d[1] == 'M') {
        uint32_t dataOff = 0;
        int32_t w = 0, h = 0;
        uint16_t bpp = 0;
        std::memcpy(&dataOff, d + 10, 4);
        std::memcpy(&w, d + 18, 4);
        std::memcpy(&h, d + 22, 4);
        std::memcpy(&bpp, d + 28, 2);
        int absH = std::abs(h);
        if (w > 0 && w <= 128 && absH > 0 && absH <= 128 && bpp == 32 &&
            size_t(dataOff) + size_t(w) * size_t(absH) * 4 <= sz) {
            Image img(Image::ARGB, w, absH, true, SoftwareImageType{});
            Image::BitmapData bd(img, Image::BitmapData::writeOnly);
            bool bottomUp = h > 0;
            for (int y = 0; y < absH; ++y) {
                int srcY = bottomUp ? (absH - 1 - y) : y;
                const uint8_t *src = d + dataOff + size_t(srcY) * size_t(w) * 4;
                auto *dst = bd.getLinePointer(y);
                for (int x = 0; x < w; ++x) {
                    PixelARGB px(src[3], src[2], src[1], src[0]);
                    px.premultiply();
                    reinterpret_cast<PixelARGB *>(dst)[x] = px;
                    src += 4;
                }
            }
            return img;
        }
    }
    return ImageFileFormat::loadFrom(d, sz);
}

String formatSliderValue(double v, int decimals, const String &unit, bool signedPlus = false) {
    if (unit == " Hz" && v >= 1000.0) {
        double khz = v / 1000.0;
        String num = (khz >= 10.0 || std::abs(khz - std::round(khz)) < 0.05) ? String(roundToInt(khz))
                                                                            : String(khz, 1);
        return num + " kHz";
    }
    String num = decimals > 0 ? String(v, decimals) : String(roundToInt(v));
    if (signedPlus && v > 0.0001)
        num = "+" + num;
    return num + unit;
}

// Exact biquad magnitude evaluation matching rust-console/src/dsp.rs
struct BiquadMag {
    double b0 = 1, b1 = 0, b2 = 0, a1 = 0, a2 = 0;

    static BiquadMag highpass(double sr, double freq, double q = 0.7071) {
        double f = jlimit(20.0, sr * 0.45, freq);
        double w0 = 2.0 * MathConstants<double>::pi * f / sr;
        double cw = std::cos(w0), alpha = std::sin(w0) / (2.0 * jmax(0.1, q));
        double a0 = 1.0 + alpha;
        return {(1.0 + cw) * 0.5 / a0, -(1.0 + cw) / a0, (1.0 + cw) * 0.5 / a0, -2.0 * cw / a0,
                (1.0 - alpha) / a0};
    }
    static BiquadMag peaking(double sr, double freq, double q, double gainDb) {
        if (std::abs(gainDb) < 0.02)
            return {};
        double f = jlimit(20.0, sr * 0.45, freq);
        double A = std::pow(10.0, gainDb / 40.0);
        double w0 = 2.0 * MathConstants<double>::pi * f / sr;
        double cw = std::cos(w0), alpha = std::sin(w0) / (2.0 * jmax(0.2, q));
        double a0 = 1.0 + alpha / A;
        return {(1.0 + alpha * A) / a0, -2.0 * cw / a0, (1.0 - alpha * A) / a0, -2.0 * cw / a0,
                (1.0 - alpha / A) / a0};
    }
    static BiquadMag lowShelf(double sr, double freq, double gainDb) {
        if (std::abs(gainDb) < 0.02)
            return {};
        double f = jlimit(20.0, sr * 0.45, freq);
        double A = std::pow(10.0, gainDb / 40.0);
        double w0 = 2.0 * MathConstants<double>::pi * f / sr;
        double cw = std::cos(w0), alpha = std::sin(w0) * 0.5 * std::sqrt(2.0);
        double tsa = 2.0 * std::sqrt(A) * alpha;
        double a0 = (A + 1.0) + (A - 1.0) * cw + tsa;
        return {A * ((A + 1.0) - (A - 1.0) * cw + tsa) / a0, 2.0 * A * ((A - 1.0) - (A + 1.0) * cw) / a0,
                A * ((A + 1.0) - (A - 1.0) * cw - tsa) / a0, -2.0 * ((A - 1.0) + (A + 1.0) * cw) / a0,
                ((A + 1.0) + (A - 1.0) * cw - tsa) / a0};
    }
    static BiquadMag highShelf(double sr, double freq, double gainDb) {
        if (std::abs(gainDb) < 0.02)
            return {};
        double f = jlimit(200.0, sr * 0.45, freq);
        double A = std::pow(10.0, gainDb / 40.0);
        double w0 = 2.0 * MathConstants<double>::pi * f / sr;
        double cw = std::cos(w0), alpha = std::sin(w0) * 0.5 * std::sqrt(2.0);
        double tsa = 2.0 * std::sqrt(A) * alpha;
        double a0 = (A + 1.0) - (A - 1.0) * cw + tsa;
        return {A * ((A + 1.0) + (A - 1.0) * cw + tsa) / a0, -2.0 * A * ((A - 1.0) + (A + 1.0) * cw) / a0,
                A * ((A + 1.0) + (A - 1.0) * cw - tsa) / a0, 2.0 * ((A - 1.0) - (A + 1.0) * cw) / a0,
                ((A + 1.0) - (A - 1.0) * cw - tsa) / a0};
    }
    double magSq(double sr, double freq) const {
        double w = 2.0 * MathConstants<double>::pi * freq / sr;
        double cw = std::cos(w), sw = std::sin(w);
        double c2w = std::cos(2.0 * w), s2w = std::sin(2.0 * w);
        double nr = b0 + b1 * cw + b2 * c2w;
        double ni = -b1 * sw - b2 * s2w;
        double dr = 1.0 + a1 * cw + a2 * c2w;
        double di = -a1 * sw - a2 * s2w;
        return (nr * nr + ni * ni) / jmax(1e-18, dr * dr + di * di);
    }
};

struct EqGraphState {
    Box plotBounds;
    Box fullBounds;
    bool active = false;
    int dragNode = -1; // 0=HPF, 1=Low, 2=Mid, 3=High
    int hoverNode = -1;

    float freqToX(double hz) const {
        double norm = std::log(jlimit(20.0, 20000.0, hz) / 20.0) / std::log(1000.0);
        return float(plotBounds.getX() + norm * plotBounds.getWidth());
    }
    double xToFreq(int x) const {
        double norm = jlimit(0.0, 1.0, double(x - plotBounds.getX()) / jmax(1, plotBounds.getWidth()));
        return 20.0 * std::pow(1000.0, norm);
    }
    float dbToY(double db) const {
        double norm = jlimit(0.0, 1.0, (18.0 - db) / 36.0);
        return float(plotBounds.getY() + norm * plotBounds.getHeight());
    }
    double yToDb(int y) const {
        double norm = jlimit(0.0, 1.0, double(y - plotBounds.getY()) / jmax(1, plotBounds.getHeight()));
        return 18.0 - norm * 36.0;
    }
};


struct Action {
    Box bounds;
    String name;
    int i = 0, t = 0;
    String s, k;
};

struct SliderWidget {
    enum Kind { VerticalFader, HorizontalBar, DspSlider, RotaryKnob };
    String key;
    Kind kind = HorizontalBar;
    Box hitBounds, trackBounds, labelBounds, dbLabelBounds, repaintBounds;
    String cmd;
    int i = 0, t = 0;
    String param;
    String shortLabel;
    double lo = 0, hi = 100, step = 1, value = 0, defaultVal = 0;
    String unit;
    int decimals = 0;
    bool signedPlus = false;
    bool bipolar = false;
    bool logarithmic = false;
    bool enabled = true;
    Col colour = mint;
    bool compact = false;
    bool muted = false;
    bool focused = true;
    int capWidth = 22;
    int labelAlign = Justification::centred;
    float labelFontPx = 11.5f;
    Col labelCol = ink;
    bool monoReadout = true;

    double normFromValue(double v) const {
        if (logarithmic && lo > 0.0 && hi > lo)
            return jlimit(0.0, 1.0, std::log(jlimit(lo, hi, v) / lo) / std::log(hi / lo));
        return jlimit(0.0, 1.0, (v - lo) / jmax(0.0001, hi - lo));
    }
    double valueFromNorm(double norm) const {
        double n = jlimit(0.0, 1.0, norm);
        double raw = (logarithmic && lo > 0.0 && hi > lo) ? lo * std::pow(hi / lo, n) : lo + n * (hi - lo);
        return jlimit(lo, hi, std::round(raw / step) * step);
    }
    double valueFromPoint(Point<int> pt) const {
        double frac = kind == VerticalFader
                          ? double(trackBounds.getBottom() - pt.y) / jmax(1, trackBounds.getHeight())
                          : double(pt.x - trackBounds.getX()) / jmax(1, trackBounds.getWidth());
        return valueFromNorm(frac);
    }
};

struct Meter {
    Box bounds;
    String id;
    int lane = 0, lit = -1, peakPx = -1, holdFrames = 0;
    int stripIndex = -1, mixIndex = -1;
};

struct GrMeter {
    enum Kind { GateLed, CompGr, DeessGr, LimitGr };
    Box bounds, textBounds;
    String target;
    Kind kind = CompGr;
    bool vertical = false;
    float level = -1.f;
    float rawDb = 0.f;
};

class Mixer final : public Component, private AsyncUpdater {
    void *engine = nullptr;
    var state, peaks, dspTel;
    std::vector<Action> actions;
    std::vector<SliderWidget> sliders;
    std::vector<Meter> meters;
    std::vector<GrMeter> grMeters;
    std::map<String, Image> appIcons;
    bool appearanceOpen = false;
    int dragSlider = -1, focusSlider = -1;
    int dragStartY = 0;
    double dragStartNorm = 0.0;
    EqGraphState eqGraph;
    Box compCurveBounds;
    bool compCurveActive = false;
    Image surface;
    TextEditor editor, search;
    String page, title, filter, statusText;
    Box statusBounds;
    int offset = 0, maxOffset = 0, scrollStep = 1, lastSubTab = -1;
    bool inPanel = false, modal = false;

    static void wake(void *p) { static_cast<Mixer *>(p)->triggerAsyncUpdate(); }
    static void receive(void *p, const unsigned char *text, size_t size) {
        static_cast<Mixer *>(p)->consume(JSON::parse(String::fromUTF8((const char *)text, (int)size)));
    }
    void handleAsyncUpdate() override {
        if (engine)
            sona_dispatch(engine, nullptr, this, receive);
    }

    void syncSliderIntoState(const String &key, double val) {
        if (key.startsWith("fader:")) {
            auto parts = StringArray::fromTokens(key, ":", "");
            if (parts.size() == 3) {
                int i = parts[1].getIntValue(), l = parts[2].getIntValue();
                if (auto *arr = state["strips"].getArray(); arr && i >= 0 && i < arr->size() && l >= 0 && l < 2)
                    if (auto *obj = (*arr)[i].getDynamicObject())
                        obj->setProperty(mixFields[l], val / 100.0);
            }
        } else if (key == "gain") {
            if (auto *arr = state["strips"].getArray(); arr && !arr->isEmpty())
                if (auto *obj = (*arr)[0].getDynamicObject())
                    obj->setProperty("gain", val);
        } else if (key.startsWith("bus:")) {
            int t = key.substring(4).getIntValue();
            if (t >= 0 && t < 4)
                if (auto *obj = state["master"].getDynamicObject())
                    obj->setProperty(String(busNames[t]) + "_level", val / 100.0);
        } else if (key.startsWith("dsp:")) {
            if (auto *dv = state["dspView"].getDynamicObject())
                if (auto *params = dv->getProperty("params").getDynamicObject())
                    params->setProperty(key.substring(4), val);
        }
    }

    void consume(const var &data) {
        if (!data.isObject())
            return;
        bool newIcons = false;
        if (auto *icoObj = data["icons"].getDynamicObject()) {
            for (auto &kv : icoObj->getProperties()) {
                auto key = kv.name.toString().toLowerCase();
                auto img = decodeBmpDataUrl(kv.value.toString());
                if (img.isValid()) {
                    appIcons[key] = img;
                    newIcons = true;
                }
            }
        }
        if (data.hasProperty("peaks"))
            peaks = data["peaks"];
        if (data.hasProperty("dsp"))
            dspTel = data["dsp"];
        if (data.hasProperty("status")) {
            auto nextStatus = data["status"].toString();
            if (nextStatus != statusText) {
                statusText = nextStatus;
                if (!statusBounds.isEmpty())
                    repaint(statusBounds);
            }
        }
        if (auto *slObj = data["sliders"].getDynamicObject()) {
            for (auto &kv : slObj->getProperties()) {
                auto key = kv.name.toString();
                double val = double(kv.value);
                syncSliderIntoState(key, val);
                for (auto &s : sliders) {
                    if (s.key == key && std::abs(s.value - val) > 0.0001) {
                        s.value = val;
                        repaint(s.repaintBounds);
                        if (eqGraph.active && (key.startsWith("dsp:eq_") || key.startsWith("dsp:hpf_") ||
                                               key == "dsp:deess_freq"))
                            repaint(eqGraph.fullBounds);
                        if (compCurveActive)
                            repaint(compCurveBounds);
                    }
                }
            }
        }
        if (data.hasProperty("view")) {
            state = data["view"];
            statusText = state["status"].toString();
            auto newPage = state["page"].toString(), newTitle = state["title"].toString();
            if (newPage != page || newTitle != title) {
                fxPress.reset();
                page = newPage;
                title = newTitle;
                offset = 0;
                lastSubTab = -1;
                focusSlider = -1;
                dragSlider = -1;
                filter.clear();
                search.clear();
            }
            int curSub = state["srcView"].isObject()    ? int(state["srcView"]["tab"])
                         : state["appsView"].isObject() ? int(state["appsView"]["filter"])
                         : state["echoView"].isObject() ? int(state["echoView"]["filter"])
                                                        : -1;
            if (curSub != lastSubTab) {
                lastSubTab = curSub;
                offset = 0;
            }
            inPanel = page != "Mixer" || bool(state["choices"]);
            bool typing = state["edit"].isString();
            modal = typing || state["confirm"].isString();
            if (typing && !editor.isVisible()) {
                editor.setText(state["edit"].toString(), false);
                editor.setVisible(true);
                editor.grabKeyboardFocus();
                editor.selectAll();
            } else if (!typing)
                editor.setVisible(false);
            if (modal || !inPanel || bool(state["choices"]) ||
                (page != "Dsp" && page != "Plugins" && page != "Midi"))
                search.setVisible(inPanel && !modal);
            search.setTextToShowWhenEmpty(page == "Midi" && !bool(state["choices"])
                                              ? u8("Канал, действие или CC") : u8("Поиск…"),dim);
            rebuild();
        } else if (newIcons && (page == "Mixer" || page == "Sources" || page == "Apps" || page == "Echo")) {
            rebuild();
        } else {
            updateMeters(false);
        }
    }

    void dispatchJson(const var &msg) {
        if (!engine)
            return;
        auto s = JSON::toString(msg, true);
        sona_dispatch(engine, s.toRawUTF8(), this, receive);
    }

    void sendAction(const Action &a) {
        if (fxAction(a) || midiAction(a) || appearanceAction(a) || surfaceAction(a))
            return;
        auto *obj = new DynamicObject();
        var msg(obj);
        obj->setProperty("cmd", a.name);
        obj->setProperty("i", a.i);
        obj->setProperty("t", a.t);
        if (a.s.isNotEmpty())
            obj->setProperty("s", a.s);
        if (a.k.isNotEmpty())
            obj->setProperty("k", a.k);
        if (a.name == "accept")
            obj->setProperty("text", editor.getText());
        dispatchJson(msg);
    }

    void sendSlider(const SliderWidget &s, double value) {
        auto *obj = new DynamicObject();
        var msg(obj);
        obj->setProperty("cmd", s.cmd);
        obj->setProperty("i", s.i);
        obj->setProperty("t", s.t);
        obj->setProperty("v", value);
        if (s.param.isNotEmpty())
            obj->setProperty("k", s.param);
        dispatchJson(msg);
    }

    void command(const String &name) { sendAction({{}, name}); }

    void hit(Box b, String name, int i = 0, int t = 0, String s = {}, String k = {}) {
        actions.push_back({b, name, i, t, s, k});
    }

    void button(Graphics &g, Box b, const String &text, String cmd, int i = 0, int t = 0,
                Col active = Colours::transparentBlack, String symbol = {}, String sArg = {},
                String kArg = {}, float fontPx = 12.f) {
        const bool on = !active.isTransparent();
        auto c = on ? active : ink;
        if (on)
            box(g, b, deck.interpolatedWith(active, .20f), 5, active.withAlpha(.62f));
        else
            shine(g, b, Col(0xff2b2f38), Col(0xff20232b), 5, lineSoft);
        if (symbol.isNotEmpty()) {
            int cx = text.isEmpty() ? b.getCentreX() : b.getCentreX() - int(text.length() * 3.1f) - 6;
            cx = jlimit(b.getX() + 10, b.getRight() - 10, cx);
            icon(g, symbol, {cx - 7, b.getCentreY() - 7, 14, 14}, c);
        }
        if (text.isNotEmpty())
            label(g, b.translated(symbol.isEmpty() ? 0 : 8, 0), text, fontPx, c, true);
        if (cmd == "button" && state["armed"].isArray() && int(state["armed"][0]) == i &&
            int(state["armed"][1]) == t) {
            g.setColour(gold);
            g.drawRoundedRectangle(b.toFloat().reduced(1.f), 5.f, 2.f);
        }
        hit(b, cmd, i, t, sArg, kArg);
    }

    void drawAppIconBox(Graphics &g, const String &exe, Box b, bool active, bool framed = true) {
        if (framed)
            box(g, b, Col(0xff131720), 7, active ? okGreen.withAlpha(.55f) : edge.brighter(.1f));
        auto it = appIcons.find(exe.toLowerCase());
        auto inner = framed ? b.reduced(4) : b;
        if (it != appIcons.end() && it->second.isValid()) {
            // Reset Graphics opacity to 1.0! Previous box(..., lineSoft) leaves low alpha in g!
            g.setOpacity(1.0f);
            g.setImageResamplingQuality(Graphics::highResamplingQuality);
            g.drawImageWithin(it->second, inner.getX(), inner.getY(), inner.getWidth(), inner.getHeight(),
                              RectanglePlacement::centred, false);
        } else {
            icon(g, "pc", inner.reduced(1), active ? okGreen : dim, 1.55f);
        }
        if (active) {
            Box dot(b.getRight() - 8, b.getBottom() - 8, 8, 8);
            g.setColour(bg);
            g.fillEllipse(dot.expanded(1).toFloat());
            g.setColour(okGreen);
            g.fillEllipse(dot.toFloat());
        }
    }

    void meter(Graphics &g, Box b, String id, int lane) {
        box(g, b, Col(0xff0a0b0e), 2, Col(0xff22262e));
        meters.push_back({b.reduced(1), id, lane, 0, 0, 0});
    }

    void updateMeters(bool all) {
        for (auto &m : meters) {
            auto pair = peaks[Identifier(m.id)];
            float val = pair.isArray() ? float(pair[m.lane]) : 0.f;
            // Engine channel peaks are stereo and pre-fader. Follow the audio engine's x² taper.
            if (m.stripIndex >= 0) {
                const auto &ch = state["strips"][m.stripIndex];
                const float f = float(ch[mixFields[m.mixIndex]]);
                val *= f * f;
            }
            int len = jmax(m.bounds.getWidth(), m.bounds.getHeight());
            int n = val > 0.00005f
                        ? roundToInt(len * jlimit(0.f, 1.f, 1.f + .42f * std::log10(jmax(.00001f, val))))
                        : 0;
            int prevLit = m.lit, prevPeak = m.peakPx;
            m.lit = n;
            if (n >= m.peakPx) {
                m.peakPx = n;
                m.holdFrames = 14;
            } else if (m.holdFrames > 0) {
                m.holdFrames--;
            } else if (m.peakPx > 0) {
                m.peakPx = jmax(0, m.peakPx - 2);
            }
            if (!all && (m.lit != prevLit || m.peakPx != prevPeak))
                repaint(m.bounds.expanded(1));
        }
        for (auto &gm : grMeters) {
            auto entry = dspTel[Identifier(gm.target)];
            float next = 0.f;
            float rawDb = 0.f;
            if (entry.isObject()) {
                if (gm.kind == GrMeter::GateLed) {
                    next = bool(entry["gate_open"]) ? 1.f : 0.f;
                } else if (gm.kind == GrMeter::CompGr) {
                    rawDb = float(entry["comp_gr_db"]);
                    next = jlimit(0.f, 1.f, rawDb / 24.f);
                } else if (gm.kind == GrMeter::DeessGr) {
                    rawDb = float(entry["deess_gr_db"]);
                    next = jlimit(0.f, 1.f, rawDb / 18.f);
                } else if (gm.kind == GrMeter::LimitGr) {
                    rawDb = float(entry["limit_gr_db"]);
                    next = jlimit(0.f, 1.f, rawDb / 18.f);
                }
            }
            if (std::abs(next - gm.level) > 0.008f || std::abs(rawDb - gm.rawDb) > 0.1f) {
                gm.level = next;
                gm.rawDb = rawDb;
                if (!all) {
                    repaint(gm.bounds.expanded(2));
                    if (!gm.textBounds.isEmpty())
                        repaint(gm.textBounds);
                }
            }
        }
    }

#include "Appearance.inc"
#include "MixerSurface.inc"
#include "MidiPanel.inc"
#include "FxPanel.inc"
    void drawSliderDynamic(Graphics &g, const SliderWidget &s) const {
        double norm = s.normFromValue(s.value);
        if (s.kind == SliderWidget::RotaryKnob) {
            auto tb = s.trackBounds;
            float cx = float(tb.getCentreX()), cy = float(tb.getCentreY());
            float rad = jmin(tb.getWidth(), tb.getHeight()) * 0.5f - 2.f;
            float arcRad = rad;
            float dialRad = jmax(8.f, rad - 4.5f);
            constexpr float startAng = MathConstants<float>::pi * 1.25f; // 7:30 (-135 deg from 12 o'clock)
            constexpr float sweepAng = MathConstants<float>::pi * 1.50f; // 270 deg clockwise
            float endAng = startAng + sweepAng;
            float valAng = startAng + float(norm) * sweepAng;

            // Background recessed track arc
            Path bgArc;
            bgArc.addCentredArc(cx, cy, arcRad, arcRad, 0.f, startAng, endAng, true);
            g.setColour(Col(0xff0b0d12));
            g.strokePath(bgArc, PathStrokeType(3.4f, PathStrokeType::curved, PathStrokeType::rounded));
            g.setColour(Colours::white.withAlpha(.07f));
            g.strokePath(bgArc, PathStrokeType(1.2f, PathStrokeType::curved, PathStrokeType::rounded));

            // Glowing value arc (bipolar from 0 dB or unipolar from min)
            Col col = s.enabled ? s.colour : dim.withAlpha(.45f);
            float a0 = s.bipolar ? (startAng + float(s.normFromValue(0.0)) * sweepAng) : startAng;
            float a1 = valAng;
            if (std::abs(a1 - a0) > 0.02f) {
                Path valArc;
                valArc.addCentredArc(cx, cy, arcRad, arcRad, 0.f, jmin(a0, a1), jmax(a0, a1), true);
                g.setColour(col.withAlpha(s.enabled ? .22f : .08f));
                g.strokePath(valArc, PathStrokeType(6.0f, PathStrokeType::curved, PathStrokeType::rounded));
                g.setColour(col);
                g.strokePath(valArc, PathStrokeType(3.0f, PathStrokeType::curved, PathStrokeType::rounded));
            }

            // Machined dark studio knob body with subtle top highlight & shadow
            g.setColour(Colours::black.withAlpha(.55f));
            g.fillEllipse(cx - dialRad, cy - dialRad + 1.5f, dialRad * 2.f, dialRad * 2.f);
            g.setGradientFill(ColourGradient(Col(0xff555a5f), cx, cy - dialRad, Col(0xff2b2e31), cx,
                                             cy + dialRad, false));
            g.fillEllipse(cx - dialRad, cy - dialRad, dialRad * 2.f, dialRad * 2.f);
            g.setColour(s.enabled ? Colours::white.withAlpha(.15f) : Colours::white.withAlpha(.07f));
            g.drawEllipse(cx - dialRad + .5f, cy - dialRad + .5f, dialRad * 2.f - 1.f, dialRad * 2.f - 1.f,
                          1.f);

            // Indicator needle
            float needleAng = valAng - MathConstants<float>::halfPi;
            float ix0 = cx + std::cos(needleAng) * (dialRad * 0.28f);
            float iy0 = cy + std::sin(needleAng) * (dialRad * 0.28f);
            float ix1 = cx + std::cos(needleAng) * (dialRad * 0.84f);
            float iy1 = cy + std::sin(needleAng) * (dialRad * 0.84f);
            g.setColour(s.enabled ? ink : dim);
            g.drawLine(ix0, iy0, ix1, iy1, 2.1f);

            // Value readout below dial
            if (!s.labelBounds.isEmpty()) {
                monoLabel(g, s.labelBounds, formatSliderValue(s.value, s.decimals, s.unit, s.signedPlus),
                          s.labelFontPx, s.enabled ? Col(0xff8ee4d3) : dim, true, Justification::centred);
            }
            return;
        }
        if (s.kind == SliderWidget::VerticalFader) {
            drawFader(g, s, norm);
        } else if (s.kind == SliderWidget::HorizontalBar) {
            drawBusLevel(g, s, norm);
        } else { // DspSlider
            auto track = s.trackBounds;
            int n = roundToInt(norm * track.getWidth());
            int barH = 5;
            int barY = track.getCentreY() - barH / 2;
            box(g, {track.getX(), barY, track.getWidth(), barH}, Col(0xff0d0f14), 2.5f);
            if (n > 0)
                box(g, {track.getX(), barY, n, barH}, s.colour, 2.5f);
            int tx = track.getX() + n;
            box(g, {tx - 6, track.getCentreY() - 6, 12, 12}, ink, 6, s.colour);
            monoLabel(g, s.labelBounds, formatSliderValue(s.value, s.decimals, s.unit, s.signedPlus),
                      s.labelFontPx, s.colour, true, Justification::centredRight);
        }
    }

    void drawEqGraphDynamic(Graphics &g) const {
        if (!eqGraph.active || !state["dspView"].isObject())
            return;
        auto params = state["dspView"]["params"];
        if (!params.isObject())
            return;
        bool bypassAll = bool(params["bypass_all"]);
        bool hpfOn = bool(params["hpf_enabled"]) && !bypassAll;
        bool eqOn = bool(params["eq_enabled"]) && !bypassAll;
        bool deessOn = bool(params["deess_enabled"]) && !bypassAll;
        double sr = jmax(44100.0, double(state["rate"]));

        double hpfFreq = double(params["hpf_freq"]);
        double lowFreq = double(params["eq_low_freq"]);
        double lowDb = double(params["eq_low_db"]);
        double midFreq = double(params["eq_mid_freq"]);
        double midDb = double(params["eq_mid_db"]);
        double midQ = double(params["eq_mid_q"]);
        double highFreq = double(params["eq_high_freq"]);
        double highDb = double(params["eq_high_db"]);
        double deessFreq = double(params["deess_freq"]);

        auto fb = eqGraph.fullBounds;
        auto pb = eqGraph.plotBounds;
        box(g, fb, Col(0xff0b0e14), 7, (eqOn || hpfOn) ? blue.withAlpha(.30f) : lineSoft);

        // Horizontal dB gridlines (+12, +6, 0, -6, -12)
        const double dbMarks[]{12.0, 6.0, 0.0, -6.0, -12.0};
        for (double db : dbMarks) {
            float y = eqGraph.dbToY(db);
            bool zero = std::abs(db) < 0.1;
            g.setColour(zero ? Colours::white.withAlpha(.18f) : Colours::white.withAlpha(.055f));
            g.drawHorizontalLine(roundToInt(y), float(pb.getX()), float(pb.getRight()));
            if (db == 12.0 || db == 0.0 || db == -12.0) {
                String lbl = db > 0 ? "+12" : (db < 0 ? "-12" : "0");
                monoLabel(g, {fb.getX() + 3, roundToInt(y) - 6, 22, 12}, lbl, 9.f,
                          zero ? dim : mutedTxt, false, Justification::centredRight);
            }
        }

        // Vertical logarithmic frequency gridlines
        const double hzMarks[]{30, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 16000};
        const char *hzLbls[]{"", "50", "100", "200", "500", "1k", "2k", "5k", "10k", ""};
        for (int i = 0; i < 10; ++i) {
            float x = eqGraph.freqToX(hzMarks[i]);
            g.setColour(Colours::white.withAlpha(.055f));
            g.drawVerticalLine(roundToInt(x), float(pb.getY()), float(pb.getBottom()));
            if (hzLbls[i][0] != '\0') {
                monoLabel(g, {roundToInt(x) - 16, pb.getBottom() + 1, 32, 12}, hzLbls[i], 9.f, mutedTxt);
            }
        }

        // De-Esser target band glow (subtle violet frequency indicator when enabled)
        if (deessOn) {
            float dx = eqGraph.freqToX(deessFreq);
            g.setColour(violet.withAlpha(.10f));
            g.fillRect(dx - 14.f, float(pb.getY()), 28.f, float(pb.getHeight()));
            g.setColour(violet.withAlpha(.42f));
            g.drawVerticalLine(roundToInt(dx), float(pb.getY()), float(pb.getBottom()));
        }

        // Compute exact biquad response across plot width
        BiquadMag fHpf = hpfOn ? BiquadMag::highpass(sr, hpfFreq, 0.7071) : BiquadMag{};
        BiquadMag fLow = eqOn ? BiquadMag::lowShelf(sr, lowFreq, lowDb) : BiquadMag{};
        BiquadMag fMid = eqOn ? BiquadMag::peaking(sr, midFreq, midQ, midDb) : BiquadMag{};
        BiquadMag fHigh = eqOn ? BiquadMag::highShelf(sr, highFreq, highDb) : BiquadMag{};

        Path curve, fillPath;
        float zeroY = eqGraph.dbToY(0.0);
        int steps = jmax(24, pb.getWidth() / 2);
        for (int s = 0; s <= steps; ++s) {
            float x = pb.getX() + float(pb.getWidth()) * float(s) / float(steps);
            double hz = eqGraph.xToFreq(roundToInt(x));
            double m2 = fHpf.magSq(sr, hz) * fLow.magSq(sr, hz) * fMid.magSq(sr, hz) * fHigh.magSq(sr, hz);
            double db = 10.0 * std::log10(jmax(1e-8, m2));
            float y = eqGraph.dbToY(db);
            if (s == 0) {
                curve.startNewSubPath(x, y);
                fillPath.startNewSubPath(x, zeroY);
                fillPath.lineTo(x, y);
            } else {
                curve.lineTo(x, y);
                fillPath.lineTo(x, y);
            }
        }
        fillPath.lineTo(float(pb.getRight()), zeroY);
        fillPath.closeSubPath();

        // Clip curve drawing to plot bounds
        Graphics::ScopedSaveState clipState(g);
        g.reduceClipRegion(pb.expanded(0, 2));

        Col curveCol = (eqOn || hpfOn) ? Col(0xff52c8ff) : dim.withAlpha(.45f);
        g.setColour(curveCol.withAlpha((eqOn || hpfOn) ? .16f : .05f));
        g.fillPath(fillPath);
        if (eqOn || hpfOn) {
            g.setColour(curveCol.withAlpha(.28f));
            g.strokePath(curve, PathStrokeType(5.0f, PathStrokeType::curved, PathStrokeType::rounded));
        }
        g.setColour(curveCol);
        g.strokePath(curve, PathStrokeType(2.0f, PathStrokeType::curved, PathStrokeType::rounded));

        // 4 Interactive Handles: HPF, Low, Mid, High
        struct NodeVis {
            float x, y;
            Col col;
            const char *tag;
            bool on;
        };
        NodeVis nodes[4]{
            {eqGraph.freqToX(hpfFreq), zeroY, mint, "HP", hpfOn},
            {eqGraph.freqToX(lowFreq), eqGraph.dbToY(lowDb), Col(0xff4cd7c8), "L", eqOn},
            {eqGraph.freqToX(midFreq), eqGraph.dbToY(midDb), blue, "M", eqOn},
            {eqGraph.freqToX(highFreq), eqGraph.dbToY(highDb), violet, "H", eqOn},
        };
        for (int ni = 0; ni < 4; ++ni) {
            const auto &nd = nodes[ni];
            bool hotNode = (eqGraph.dragNode == ni || eqGraph.hoverNode == ni);
            Col c = nd.on ? nd.col : dim.withAlpha(.55f);
            if (ni > 0 && std::abs(nd.y - zeroY) > 3.f) {
                g.setColour(c.withAlpha(.32f));
                g.drawLine(nd.x, zeroY, nd.x, nd.y, 1.f);
            }
            float r = hotNode ? 9.5f : 8.f;
            if (hotNode) {
                g.setColour(c.withAlpha(.28f));
                g.fillEllipse(nd.x - r - 3.f, nd.y - r - 3.f, (r + 3.f) * 2.f, (r + 3.f) * 2.f);
            }
            g.setColour(Col(0xff0d1118));
            g.fillEllipse(nd.x - r, nd.y - r, r * 2.f, r * 2.f);
            g.setColour(c);
            g.drawEllipse(nd.x - r, nd.y - r, r * 2.f, r * 2.f, hotNode ? 2.f : 1.5f);
            monoLabel(g, {roundToInt(nd.x - r), roundToInt(nd.y - r), roundToInt(r * 2.f), roundToInt(r * 2.f)},
                      nd.tag, ni == 0 ? 8.f : 9.f, nd.on ? ink : dim, true);
        }

        // Active node tooltip pill top-right
        int tipIdx = eqGraph.dragNode >= 0 ? eqGraph.dragNode : eqGraph.hoverNode;
        if (tipIdx >= 0 && tipIdx < 4) {
            String tip;
            if (tipIdx == 0)
                tip = u8("HPF · ") + formatSliderValue(hpfFreq, 0, " Hz");
            else if (tipIdx == 1)
                tip = u8("LOW · ") + formatSliderValue(lowFreq, 0, " Hz") + u8(" · ") +
                      formatSliderValue(lowDb, 1, " dB", true);
            else if (tipIdx == 2)
                tip = u8("MID · ") + formatSliderValue(midFreq, 0, " Hz") + u8(" · ") +
                      formatSliderValue(midDb, 1, " dB", true) + u8(" · Q ") + String(midQ, 1);
            else
                tip = u8("HIGH · ") + formatSliderValue(highFreq, 0, " Hz") + u8(" · ") +
                      formatSliderValue(highDb, 1, " dB", true);
            int tw = jmin(pb.getWidth() - 12, int(tip.length() * 6.8f) + 18);
            Box pill(pb.getRight() - tw - 4, pb.getY() + 4, tw, 20);
            box(g, pill, Col(0xe6121620), 4, blue.withAlpha(.55f));
            monoLabel(g, pill, tip, 10.f, ink, true);
        }
    }

    // ==================== VISUAL SOURCES PAGE WITH REAL APP ICONS ====================
    void drawSourcesPage(Graphics &g, Box bounds) {
        auto sv = state["srcView"];
        auto chName = sv["name"].toString();
        int tab = int(sv["tab"]);
        int chIdx = int(sv["index"]) - 1;
        bool catchall = bool(sv["systemCatchall"]);
        auto cableId = sv["virtualCableId"].toString();
        auto assignedApps = sv["assignedApps"];
        auto assignedDevs = sv["assignedDevices"];
        auto apps = sv["apps"];
        auto devices = sv["devices"];

        auto top = bounds.removeFromTop(54);
        button(g, {top.getX() + 14, top.getY() + 11, 84, 32}, String::fromUTF8("‹  Назад"), "back");
        label(g, {top.getX() + 110, top.getY() + 9, 320, 36},
              String::fromUTF8("Источники  ·  ") + chName, 19.f, ink, true, Justification::centredLeft);

        int rx = top.getRight() - 14;
        if (bool(sv["canRemove"])) {
            button(g, {rx - 96, top.getY() + 11, 96, 32}, String::fromUTF8("Удалить"), "src_remove", 0, 0,
                   red, "trash", {}, {}, 12.f);
            rx -= 104;
        }
        button(g, {rx - 102, top.getY() + 11, 102, 32}, String::fromUTF8("Очистить"), "src_clear", 0, 0, Col(),
               "x", {}, {}, 12.f);
        rx -= 110;
        button(g, {rx - 122, top.getY() + 11, 122, 32}, String::fromUTF8("Переименовать"), "src_rename", 0, 0,
               Col(), "edit", {}, {}, 12.f);

        auto work = bounds.reduced(14, 4);

        bool hasAny = catchall || cableId.isNotEmpty() || assignedApps.size() > 0 || assignedDevs.size() > 0;
        if (hasAny) {
            auto chipsBar = work.removeFromTop(34);
            int cx = chipsBar.getX();
            int maxX = chipsBar.getRight();
            auto drawChip = [&](const String &lbl, Col c, const String &vecIcon, const String &appExe,
                                const String &cmd, const String &sArg) {
                int w = jlimit(86, 210, int(lbl.length() * 7.2f) + 46);
                if (cx + w > maxX)
                    return;
                Box chip(cx, chipsBar.getY() + 2, w, 28);
                box(g, chip, face.interpolatedWith(c, .16f), 6, c.withAlpha(.55f));
                if (appExe.isNotEmpty())
                    drawAppIconBox(g, appExe, {chip.getX() + 6, chip.getY() + 5, 18, 18}, false, false);
                else
                    icon(g, vecIcon, {chip.getX() + 7, chip.getY() + 7, 14, 14}, c, 1.6f);
                label(g, chip.withTrimmedLeft(28).withTrimmedRight(22), lbl, 12.f, ink, true,
                      Justification::centredLeft);
                icon(g, "x", {chip.getRight() - 16, chip.getCentreY() - 5, 10, 10}, dim, 1.5f);
                hit(chip, cmd, 0, 0, sArg);
                cx += w + 6;
            };
            if (catchall)
                drawChip(String::fromUTF8("Системный звук"), mint, "pc", {}, "src_catchall", {});
            if (cableId.isNotEmpty()) {
                String cName = String::fromUTF8("Виртуальный кабель");
                for (int d = 0; d < devices.size(); ++d)
                    if (devices[d]["id"].toString() == cableId)
                        cName = devices[d]["name"].toString();
                drawChip(cName, violet, "cable", {}, "src_cable", cableId);
            }
            for (int a = 0; a < assignedApps.size(); ++a) {
                auto exe = assignedApps[a]["exe"].toString();
                auto nm = assignedApps[a]["name"].toString();
                drawChip(nm, blue, "pc", exe, "toggle_app", exe);
            }
            for (int d = 0; d < assignedDevs.size(); ++d) {
                auto dev = assignedDevs[d];
                drawChip(dev["name"].toString(), gold, dev["kind"].toString() == "input" ? "mic" : "sound",
                         {}, "src_dev", dev["id"].toString());
            }
            work.removeFromTop(6);
        }

        auto bar = work.removeFromTop(38);
        int tx = bar.getX();
        button(g, {tx, bar.getY() + 2, 124, 32}, String::fromUTF8("Приложения"), "src_tab", 0, 0,
               tab == 0 ? mint : Col(), "apps", {}, {}, 12.f);
        tx += 130;
        button(g, {tx, bar.getY() + 2, 134, 32}, String::fromUTF8("Вирт. кабель"), "src_tab", 1, 0,
               tab == 1 ? violet : Col(), "cable", {}, {}, 12.f);
        tx += 140;
        button(g, {tx, bar.getY() + 2, 140, 32}, String::fromUTF8("Устройства"), "src_tab", 2, 0,
               tab == 2 ? blue : Col(), "sound", {}, {}, 12.f);

        int rightX = bar.getRight();
        button(g, {rightX - 34, bar.getY() + 2, 34, 32}, "", "scan_sources", 0, 0, Col(), "refresh");
        rightX -= 40;
        button(g, {rightX - 78, bar.getY() + 2, 78, 32}, "+ .exe", "add_app_manual", 0, 0, Col(), {}, {}, {},
               12.f);
        rightX -= 86;
        int searchW = jlimit(140, 260, rightX - (tx + 148));
        search.setBounds(rightX - searchW, bar.getY() + 2, searchW, 32);

        work.removeFromTop(8);

        if (tab == 0) {
            std::vector<int> matches;
            for (int i = 0; i < apps.size(); ++i) {
                auto a = apps[i];
                bool running = !a.hasProperty("running") || bool(a["running"]);
                int curCh = int(a["channel"]);
                // Hide offline non-running presets unless assigned to this channel or explicitly searched
                if (!running && curCh != chIdx && filter.isEmpty())
                    continue;
                if (filter.isEmpty() || a["name"].toString().containsIgnoreCase(filter) ||
                    a["exe"].toString().containsIgnoreCase(filter))
                    matches.push_back(i);
            }
            const int rowH = 54;
            int visible = jmax(1, work.getHeight() / rowH);
            scrollStep = 3;
            maxOffset = jmax(0, (int)matches.size() - visible);
            offset = jlimit(0, maxOffset, offset);
            int listW = work.getWidth() - (maxOffset > 0 ? 12 : 0);

            if (matches.empty()) {
                label(g, work, u8("Приложений не найдено. Запустите программу или нажмите «+ .exe»."), 15.f,
                      dim);
                return;
            }

            for (int k = 0; k < visible && k + offset < (int)matches.size(); ++k) {
                auto a = apps[matches[k + offset]];
                auto exe = a["exe"].toString();
                auto name = a["name"].toString();
                bool active = bool(a["active"]);
                bool hasAudio = bool(a["has_audio"]);
                bool running = !a.hasProperty("running") || bool(a["running"]);
                int curCh = int(a["channel"]);
                bool checked = curCh == chIdx;
                bool onOther = curCh >= 0 && curCh != chIdx;

                Box row(work.getX(), work.getY() + k * rowH, listW, rowH - 6);
                box(g, row, checked ? face.interpolatedWith(mint, .11f) : face, 8,
                    checked ? mint.withAlpha(.65f) : lineSoft);

                Box chk(row.getX() + 12, row.getCentreY() - 9, 18, 18);
                box(g, chk, checked ? mint : deck, 4, checked ? mint : lineStrong);
                if (checked)
                    icon(g, "check", chk.reduced(2), bg, 2.2f);

                drawAppIconBox(g, exe, {row.getX() + 40, row.getCentreY() - 17, 34, 34}, active, true);

                int rightArea = onOther ? 226 : 114;
                label(g, {row.getX() + 86, row.getY() + 6, row.getWidth() - 96 - rightArea, 20}, name, 14.f,
                      running ? ink : dim, true, Justification::centredLeft);
                monoLabel(g, {row.getX() + 86, row.getY() + 26, row.getWidth() - 96 - rightArea, 16}, exe,
                          11.f, dim, false, Justification::centredLeft);

                int bx = row.getRight() - 12;
                String statusLbl = !running   ? u8("Не запущено")
                                   : active   ? u8("Звучит")
                                   : hasAudio ? u8("Аудио")
                                              : u8("Окно");
                Col stCol = !running ? mutedTxt : (active ? okGreen : (hasAudio ? blue : dim));
                int stW = !running ? 92 : 70;
                Box stPill(bx - stW, row.getCentreY() - 11, stW, 22);
                box(g, stPill, deck.interpolatedWith(stCol, active ? .18f : .08f), 5, stCol.withAlpha(.45f));
                label(g, stPill, statusLbl, 11.5f, stCol, true);
                bx -= stW + 8;

                if (onOther) {
                    auto otherCh = String::fromUTF8("→ ") + a["channel_name"].toString();
                    Box oPill(bx - 112, row.getCentreY() - 11, 112, 22);
                    box(g, oPill, deck, 5, violet.withAlpha(.5f));
                    label(g, oPill, otherCh, 11.5f, violet, true);
                }
                hit(row, "toggle_app", 0, 0, exe);
            }
            if (maxOffset > 0)
                drawScrollbar(g, {work.getRight() - 6, work.getY(), 6, work.getHeight()}, offset, visible,
                              (int)matches.size());
        } else if (tab == 1) {
            auto info = work.removeFromTop(48);
            box(g, info, deck, 8, violet.withAlpha(.35f));
            icon(g, "cable", {info.getX() + 14, info.getCentreY() - 9, 18, 18}, violet);
            label(g, info.withTrimmedLeft(42).withTrimmedRight(186),
                  String::fromUTF8("Привяжите виртуальный кабель: выбранные приложения канала будут направлены Windows в него без дублей."),
                  12.f, dim.brighter(.15f), false, Justification::centredLeft);
            button(g, {info.getRight() - 178, info.getCentreY() - 14, 166, 28},
                   String::fromUTF8("Настроить кабели →"), "Audio", 0, 0, violet, {}, {}, {}, 12.f);
            work.removeFromTop(8);

            std::vector<int> virt, otherOut;
            for (int i = 0; i < devices.size(); ++i) {
                if (devices[i]["kind"].toString() != "output")
                    continue;
                auto nm = devices[i]["name"].toString();
                if (filter.isNotEmpty() && !nm.containsIgnoreCase(filter))
                    continue;
                auto low = nm.toLowerCase();
                if (low.contains("sona") || low.contains("cable") || low.contains("virtual") ||
                    low.contains("loop") || low.contains("elgato"))
                    virt.push_back(i);
                else
                    otherOut.push_back(i);
            }
            std::vector<int> shown = !virt.empty() ? virt : otherOut;
            const int rowH = 52;
            int visible = jmax(1, work.getHeight() / rowH);
            scrollStep = 3;
            maxOffset = jmax(0, (int)shown.size() - visible);
            offset = jlimit(0, maxOffset, offset);
            int listW = work.getWidth() - (maxOffset > 0 ? 12 : 0);

            for (int k = 0; k < visible && k + offset < (int)shown.size(); ++k) {
                auto d = devices[shown[k + offset]];
                auto did = d["id"].toString();
                bool on = did == cableId;
                Box row(work.getX(), work.getY() + k * rowH, listW, rowH - 6);
                box(g, row, on ? face.interpolatedWith(violet, .15f) : face, 8,
                    on ? violet.withAlpha(.7f) : lineSoft);
                Box icoBox(row.getX() + 12, row.getCentreY() - 15, 30, 30);
                box(g, icoBox, deck, 6, on ? violet.withAlpha(.5f) : lineSoft);
                icon(g, "cable", icoBox.reduced(6), on ? violet : dim);
                label(g, {row.getX() + 54, row.getY() + 6, row.getWidth() - 170, 20}, d["name"].toString(),
                      14.f, ink, true, Justification::centredLeft);
                label(g, {row.getX() + 54, row.getY() + 26, row.getWidth() - 170, 15},
                      String::fromUTF8("Виртуальный кабель канала"), 11.5f, dim, false,
                      Justification::centredLeft);
                Box pill(row.getRight() - 102, row.getCentreY() - 12, 90, 24);
                box(g, pill, on ? violet.withAlpha(.22f) : deck, 5, on ? violet : lineSoft);
                label(g, pill, on ? String::fromUTF8("Привязан") : String::fromUTF8("Выбрать"), 12.f,
                      on ? violet : dim, true);
                hit(row, "src_cable", 0, 0, did);
            }
            if (maxOffset > 0)
                drawScrollbar(g, {work.getRight() - 6, work.getY(), 6, work.getHeight()}, offset, visible,
                              (int)shown.size());
        } else {
            std::vector<int> matches;
            for (int i = 0; i < devices.size(); ++i) {
                if (filter.isEmpty() || devices[i]["name"].toString().containsIgnoreCase(filter))
                    matches.push_back(i);
            }
            int totalItems = 1 + (int)matches.size();
            const int rowH = 52;
            int visible = jmax(1, work.getHeight() / rowH);
            scrollStep = 3;
            maxOffset = jmax(0, totalItems - visible);
            offset = jlimit(0, maxOffset, offset);
            int listW = work.getWidth() - (maxOffset > 0 ? 12 : 0);

            for (int k = 0; k < visible && k + offset < totalItems; ++k) {
                int idx = k + offset;
                Box row(work.getX(), work.getY() + k * rowH, listW, rowH - 6);
                if (idx == 0) {
                    box(g, row, catchall ? face.interpolatedWith(mint, .14f) : face, 8,
                        catchall ? mint.withAlpha(.7f) : lineSoft);
                    Box chk(row.getX() + 12, row.getCentreY() - 9, 18, 18);
                    box(g, chk, catchall ? mint : deck, 4, catchall ? mint : lineStrong);
                    if (catchall)
                        icon(g, "check", chk.reduced(2), bg, 2.2f);
                    Box icoBox(row.getX() + 40, row.getCentreY() - 15, 30, 30);
                    box(g, icoBox, deck, 6, catchall ? mint.withAlpha(.5f) : lineSoft);
                    icon(g, "pc", icoBox.reduced(6), catchall ? mint : dim);
                    label(g, {row.getX() + 82, row.getY() + 6, row.getWidth() - 180, 20},
                          String::fromUTF8("Системный звук Windows"), 14.f, ink, true,
                          Justification::centredLeft);
                    label(g, {row.getX() + 82, row.getY() + 26, row.getWidth() - 180, 15},
                          String::fromUTF8("Все приложения, не назначенные на другие каналы (без дублей)"),
                          11.5f, dim, false, Justification::centredLeft);
                    Box pill(row.getRight() - 88, row.getCentreY() - 11, 76, 22);
                    box(g, pill, deck.interpolatedWith(mint, .15f), 5, mint.withAlpha(.5f));
                    label(g, pill, "System", 11.5f, mint, true);
                    hit(row, "src_catchall");
                } else {
                    auto d = devices[matches[idx - 1]];
                    auto did = d["id"].toString();
                    bool isIn = d["kind"].toString() == "input";
                    bool on = false;
                    for (int ad = 0; ad < assignedDevs.size(); ++ad)
                        if (assignedDevs[ad]["id"].toString() == did)
                            on = true;
                    box(g, row, on ? face.interpolatedWith(blue, .14f) : face, 8,
                        on ? blue.withAlpha(.7f) : lineSoft);
                    Box chk(row.getX() + 12, row.getCentreY() - 9, 18, 18);
                    box(g, chk, on ? blue : deck, 4, on ? blue : lineStrong);
                    if (on)
                        icon(g, "check", chk.reduced(2), bg, 2.2f);
                    Box icoBox(row.getX() + 40, row.getCentreY() - 15, 30, 30);
                    box(g, icoBox, deck, 6, on ? blue.withAlpha(.5f) : lineSoft);
                    icon(g, isIn ? "mic" : "sound", icoBox.reduced(6), on ? blue : dim);
                    label(g, {row.getX() + 82, row.getY() + 6, row.getWidth() - 180, 20}, d["name"].toString(),
                          14.f, ink, true, Justification::centredLeft);
                    label(g, {row.getX() + 82, row.getY() + 26, row.getWidth() - 180, 15},
                          isIn ? String::fromUTF8("Аудиовход (микрофон / линейный)")
                               : String::fromUTF8("Захват выхода (WASAPI Loopback)"),
                          11.5f, dim, false, Justification::centredLeft);
                    Box pill(row.getRight() - 88, row.getCentreY() - 11, 76, 22);
                    box(g, pill, deck, 5, (isIn ? hot : blue).withAlpha(.45f));
                    label(g, pill, isIn ? String::fromUTF8("Вход") : "Loopback", 11.5f, isIn ? hot : blue,
                          true);
                    hit(row, "src_dev", 0, 0, did);
                }
            }
            if (maxOffset > 0)
                drawScrollbar(g, {work.getRight() - 6, work.getY(), 6, work.getHeight()}, offset, visible,
                              totalItems);
        }
    }

    // ==================== APPS CARD GRID WITH REAL WINDOWS ICONS ====================
    void drawAppsPage(Graphics &g, Box bounds) {
        auto av = state["appsView"];
        int flt = int(av["filter"]);
        auto channels = av["channels"];
        auto apps = av["apps"];

        auto top = bounds.removeFromTop(54);
        button(g, {top.getX() + 14, top.getY() + 11, 84, 32}, String::fromUTF8("‹  Назад"), "back");
        label(g, {top.getX() + 110, top.getY() + 9, 160, 36}, String::fromUTF8("Программы"), 20.f, ink, true,
              Justification::centredLeft);

        int fx = top.getX() + 260;
        button(g, {fx, top.getY() + 11, 64, 32}, String::fromUTF8("Все"), "apps_filter", 0, 0,
               flt == 0 ? mint : Col(), {}, {}, {}, 12.f);
        button(g, {fx + 70, top.getY() + 11, 102, 32}, String::fromUTF8("Со звуком"), "apps_filter", 1, 0,
               flt == 1 ? mint : Col(), {}, {}, {}, 12.f);
        button(g, {fx + 178, top.getY() + 11, 112, 32}, String::fromUTF8("Назначенные"), "apps_filter", 2, 0,
               flt == 2 ? blue : Col(), {}, {}, {}, 12.f);

        int rightX = top.getRight() - 14;
        button(g, {rightX - 34, top.getY() + 11, 34, 32}, "", "scan_sources", 0, 0, Col(), "refresh");
        rightX -= 40;
        button(g, {rightX - 84, top.getY() + 11, 84, 32}, "+ .exe", "add_app_manual", 0, 0, Col(), {}, {}, {},
               12.f);
        rightX -= 92;
        int searchW = jlimit(140, 260, rightX - (fx + 300));
        search.setBounds(rightX - searchW, top.getY() + 11, searchW, 32);

        auto work = bounds.reduced(14, 6);
        std::vector<int> matches;
        for (int i = 0; i < apps.size(); ++i) {
            auto a = apps[i];
            bool running = !a.hasProperty("running") || bool(a["running"]);
            // Hide non-running / non-existent preset apps from "Все" and "Со звуком"!
            if (flt == 0 && !running)
                continue;
            if (flt == 1 && !bool(a["has_audio"]) && !bool(a["active"]))
                continue;
            if (flt == 2 && int(a["channel"]) < 0)
                continue;
            if (filter.isEmpty() || a["name"].toString().containsIgnoreCase(filter) ||
                a["exe"].toString().containsIgnoreCase(filter))
                matches.push_back(i);
        }

        if (matches.empty()) {
            label(g, work, u8("Приложений по фильтру не найдено. Запустите программу или нажмите «+ .exe»."),
                  15.f, dim);
            return;
        }

        int cols = work.getWidth() >= 920 ? 2 : 1;
        const int cardH = 98, gap = 10;
        int totalRows = ((int)matches.size() + cols - 1) / cols;
        int visibleRows = jmax(1, (work.getHeight() + gap) / (cardH + gap));
        scrollStep = 1;
        maxOffset = jmax(0, totalRows - visibleRows);
        offset = jlimit(0, maxOffset, offset);
        int availW = work.getWidth() - (maxOffset > 0 ? 12 : 0);
        int cardW = (availW - (cols - 1) * gap) / cols;

        for (int r = 0; r < visibleRows && r + offset < totalRows; ++r) {
            for (int c = 0; c < cols; ++c) {
                int idx = (r + offset) * cols + c;
                if (idx >= (int)matches.size())
                    break;
                auto a = apps[matches[idx]];
                auto exe = a["exe"].toString();
                auto name = a["name"].toString();
                bool active = bool(a["active"]);
                bool hasAudio = bool(a["has_audio"]);
                bool running = !a.hasProperty("running") || bool(a["running"]);
                int curCh = int(a["channel"]);

                Box card(work.getX() + c * (cardW + gap), work.getY() + r * (cardH + gap), cardW, cardH);
                box(g, card, active ? Col(0xff141c1a) : deck, 10,
                    active ? okGreen.withAlpha(.42f) : lineSoft);

                drawAppIconBox(g, exe, {card.getX() + 12, card.getY() + 10, 40, 40}, active, true);
                label(g, {card.getX() + 62, card.getY() + 10, card.getWidth() - 74, 21}, name, 14.f,
                      running ? ink : dim, true, Justification::centredLeft);
                String sub = exe;
                if (!running)
                    sub += u8("  ·  Не запущено");
                else if (active)
                    sub += u8("  ·  Звучит");
                else if (hasAudio)
                    sub += u8("  ·  Аудио");
                monoLabel(g, {card.getX() + 62, card.getY() + 31, card.getWidth() - 74, 17}, sub, 11.f,
                          active ? okGreen : (!running ? mutedTxt : dim), false, Justification::centredLeft);

                int pillCount = 1 + channels.size();
                int pillGap = 5;
                int px = card.getX() + 12;
                int py = card.getY() + 60;
                int totalPillW = card.getWidth() - 24;
                int pw = jmax(42, (totalPillW - (pillCount - 1) * pillGap) / pillCount);
                for (int p = 0; p < pillCount; ++p) {
                    int targetCh = p - 1;
                    bool sel = (curCh == targetCh);
                    Col pCol = targetCh < 0 ? dim : stripAccents[(targetCh + 1) % 9];
                    Box pill(px + p * (pw + pillGap), py, pw, 26);
                    if (pill.getRight() > card.getRight() - 8)
                        break;
                    box(g, pill, sel ? face.interpolatedWith(pCol, .25f) : Col(0xff181b21), 5,
                        sel ? pCol : lineSoft);
                    label(g, pill.reduced(3, 0),
                          targetCh < 0 ? String::fromUTF8("Авто") : channels[targetCh].toString(), 11.5f,
                          sel ? (targetCh < 0 ? ink : pCol) : dim, sel);
                    hit(pill, "assign_app", targetCh, 0, exe);
                }
            }
        }
        if (maxOffset > 0)
            drawScrollbar(g, {work.getRight() - 6, work.getY(), 6, work.getHeight()}, offset, visibleRows,
                          totalRows);
    }

    // ==================== DEDICATED ECHO GUARD PAGE (CLEAN 2-COLUMN STUDIO UI) ====================
    void drawEchoPage(Graphics &g, Box bounds) {
        auto ev = state["echoView"];
        bool enabled = bool(ev["enabled"]);
        bool strict = bool(ev["strict"]);
        auto targetName = ev["targetName"].toString();
        int ownedCount = int(ev["ownedCount"]);
        auto errStr = ev["error"].isString() ? ev["error"].toString() : String();
        auto sessions = ev["sessions"];
        int flt = int(ev["filter"]);
        auto apps = ev["apps"];

        auto top = bounds.removeFromTop(54);
        button(g, {top.getX() + 14, top.getY() + 11, 84, 32}, u8("‹  Назад"), "back");
        label(g, {top.getX() + 110, top.getY() + 9, 130, 36}, u8("Антиэхо"), 20.f, ink, true,
              Justification::centredLeft);

        // Live protection status badge
        String stBadge = enabled ? (ownedCount > 0 ? (u8("Активно · заглушено ") + String(ownedCount))
                                                   : u8("Защита активна"))
                                 : u8("Выключено");
        int stW = enabled ? 186 : 112;
        Box stBox(top.getX() + 230, top.getY() + 14, stW, 26);
        box(g, stBox, enabled ? okGreen.withAlpha(.15f) : deck, 13.f,
            enabled ? okGreen.withAlpha(.55f) : lineSoft);
        g.setColour(enabled ? okGreen : mutedTxt);
        g.fillEllipse(float(stBox.getX() + 11), float(stBox.getCentreY() - 3.5f), 7.f, 7.f);
        label(g, stBox.withTrimmedLeft(22).withTrimmedRight(8), stBadge, 12.f, enabled ? okGreen : dim, true,
              Justification::centredLeft);

        search.setBounds(top.getRight() - 254, top.getY() + 11, 240, 32);

        auto work = bounds.reduced(14, 6).withTrimmedBottom(6);
        int gap = 14;
        int leftW = jlimit(300, 396, roundToInt(work.getWidth() * 0.37f));
        Box leftCol = work.removeFromLeft(leftW);
        work.removeFromLeft(gap);
        Box rightCol = work;

        // --- LEFT COLUMN: Controls & Explanation ---
        // 1. Main Switch Card
        {
            Box card = leftCol.removeFromTop(108);
            box(g, card, enabled ? Col(0xff141f1c) : Col(0xff171a22), 10,
                enabled ? okGreen.withAlpha(.55f) : lineSoft);
            icon(g, "echo", {card.getX() + 14, card.getY() + 15, 20, 20}, enabled ? okGreen : dim, 1.65f);
            label(g, {card.getX() + 42, card.getY() + 12, card.getWidth() - 108, 24}, u8("Защита от эха"),
                  15.5f, ink, true, Justification::centredLeft);
            Box swBox(card.getRight() - 58, card.getY() + 12, 46, 26);
            drawToggleSwitch(g, swBox, enabled, okGreen);
            g.setColour(dim);
            g.setFont(FontOptions("Segoe UI", 12.f, Font::plain));
            g.drawFittedText(
                u8("Глушит дубликат звука на наушниках или колонках, если программа уже идёт через виртуальный кабель."),
                card.reduced(14, 0).withTrimmedTop(46).withTrimmedBottom(10), Justification::topLeft, 3);
            hit(card, "echo_toggle");
        }
        leftCol.removeFromTop(10);

        // 2. Physical Output Selector Card
        {
            Box card = leftCol.removeFromTop(88);
            box(g, card, Col(0xff171a22), 10, lineSoft);
            label(g, {card.getX() + 14, card.getY() + 10, card.getWidth() - 28, 18},
                  u8("Физический выход (наушники / колонки)"), 12.f, dim, true, Justification::centredLeft);
            Box sel(card.getX() + 14, card.getY() + 36, card.getWidth() - 28, 38);
            shine(g, sel, Col(0xff252a35), Col(0xff1c2029), 7,
                  targetName.isNotEmpty() ? mint.withAlpha(.42f) : lineStrong);
            icon(g, "sound", {sel.getX() + 11, sel.getCentreY() - 7, 15, 15},
                 targetName.isNotEmpty() ? mint : dim, 1.55f);
            label(g, sel.withTrimmedLeft(34).withTrimmedRight(28),
                  targetName.isNotEmpty() ? targetName : u8("Выберите физический выход…"), 13.f,
                  targetName.isNotEmpty() ? ink : dim, true, Justification::centredLeft);
            icon(g, "chevronDown", {sel.getRight() - 22, sel.getCentreY() - 6, 12, 12}, dim, 1.6f);
            hit(sel, "echo_target");
        }
        leftCol.removeFromTop(10);

        // 3. Strict Mode Card
        {
            Box card = leftCol.removeFromTop(98);
            box(g, card, Col(0xff171a22), 10, strict ? blue.withAlpha(.35f) : lineSoft);
            label(g, {card.getX() + 14, card.getY() + 12, card.getWidth() - 76, 22},
                  u8("Только при активном кабеле"), 14.f, ink, true, Justification::centredLeft);
            Box swBox(card.getRight() - 58, card.getY() + 11, 46, 24);
            drawToggleSwitch(g, swBox, strict, blue);
            g.setColour(dim);
            g.setFont(FontOptions("Segoe UI", 12.f, Font::plain));
            g.drawFittedText(
                u8("Глушить приложение на выходе только пока оно реально звучит через виртуальный кабель."),
                card.reduced(14, 0).withTrimmedTop(42).withTrimmedBottom(8), Justification::topLeft, 3);
            hit(card, "echo_strict");
        }
        leftCol.removeFromTop(10);

        // 4. Live Sessions / Error Card
        {
            Box card = leftCol;
            box(g, card, Col(0xff14171f), 10, errStr.isNotEmpty() ? red.withAlpha(.55f) : lineSoft);
            monoLabel(g, {card.getX() + 14, card.getY() + 10, card.getWidth() - 28, 18},
                      u8("АКТИВНЫЕ СЕССИИ"), 10.5f, dim, true, Justification::centredLeft);
            auto body = card.withTrimmedTop(32).reduced(12, 4);
            if (errStr.isNotEmpty()) {
                box(g, body.withHeight(jmin(64, body.getHeight())), red.withAlpha(.15f), 7,
                    red.withAlpha(.55f));
                g.setColour(red.brighter(.35f));
                g.setFont(FontOptions("Segoe UI", 12.f, Font::plain));
                g.drawFittedText(errStr, body.reduced(8, 6), Justification::topLeft, 3);
            } else if (sessions.isArray() && sessions.size() > 0) {
                int maxRows = jmin(sessions.size(), jmax(1, body.getHeight() / 36));
                for (int si = 0; si < maxRows; ++si) {
                    auto rowObj = sessions[si];
                    bool muted = bool(rowObj["muted"]);
                    Box r(body.getX(), body.getY() + si * 36, body.getWidth(), 32);
                    box(g, r, Col(0xff1b1f29), 6, lineSoft);
                    monoLabel(g, r.withTrimmedLeft(10).withTrimmedRight(82), rowObj["app"].toString(), 12.f,
                              ink, true, Justification::centredLeft);
                    Box pill(r.getRight() - 74, r.getCentreY() - 10, 66, 20);
                    box(g, pill, muted ? okGreen.withAlpha(.18f) : blue.withAlpha(.15f), 4,
                        muted ? okGreen.withAlpha(.6f) : blue.withAlpha(.5f));
                    monoLabel(g, pill, muted ? "MUTED" : u8("Активно"), 10.f, muted ? okGreen : blue, true);
                }
            } else {
                label(g, body, u8("Нет активных аудиосессий\nзащищённых приложений"), 12.5f, mutedTxt);
            }
        }

        // --- RIGHT COLUMN: Protected Apps Grid ---
        auto rHdr = rightCol.removeFromTop(38);
        int protCnt = 0;
        for (int i = 0; i < apps.size(); ++i)
            if (bool(apps[i]["protected"]))
                protCnt++;
        monoLabel(g, {rHdr.getX(), rHdr.getY(), 210, 32},
                  u8("ЗАЩИЩЁННЫЕ ПРИЛОЖЕНИЯ  (") + String(protCnt) + ")", 11.5f, dim, true,
                  Justification::centredLeft);

        int rx = rHdr.getRight();
        button(g, {rx - 78, rHdr.getY() + 1, 78, 30}, "+ .exe", "echo_add_manual", 0, 0, Col(), {}, {}, {},
               12.f);
        rx -= 86;
        button(g, {rx - 94, rHdr.getY() + 1, 94, 30}, u8("Все окна"), "echo_filter", 1, 0,
               flt == 1 ? blue : Col(), {}, {}, {}, 11.5f);
        rx -= 100;
        button(g, {rx - 86, rHdr.getY() + 1, 86, 30}, u8("С аудио"), "echo_filter", 0, 0,
               flt == 0 ? mint : Col(), {}, {}, {}, 11.5f);

        rightCol.removeFromTop(6);

        std::vector<int> matches;
        for (int i = 0; i < apps.size(); ++i) {
            auto a = apps[i];
            bool isProt = bool(a["protected"]);
            bool hasAud = bool(a["has_audio"]) || bool(a["active"]);
            if (flt == 0 && !isProt && !hasAud && filter.isEmpty())
                continue;
            if (filter.isEmpty() || a["name"].toString().containsIgnoreCase(filter) ||
                a["exe"].toString().containsIgnoreCase(filter))
                matches.push_back(i);
        }

        if (matches.empty()) {
            box(g, rightCol, deck, 10, lineSoft);
            label(g, rightCol,
                  u8("Нет приложений с аудио. Нажмите «Все окна» или «+ .exe», чтобы добавить процесс вручную."),
                  13.5f, dim);
            return;
        }

        int cols = rightCol.getWidth() >= 560 ? 2 : 1;
        const int cardH = 66, cgap = 10;
        int totalRows = ((int)matches.size() + cols - 1) / cols;
        int visibleRows = jmax(1, (rightCol.getHeight() + cgap) / (cardH + cgap));
        scrollStep = 2;
        maxOffset = jmax(0, totalRows - visibleRows);
        offset = jlimit(0, maxOffset, offset);
        int availW = rightCol.getWidth() - (maxOffset > 0 ? 12 : 0);
        int cardW = (availW - (cols - 1) * cgap) / cols;

        for (int r = 0; r < visibleRows && r + offset < totalRows; ++r) {
            for (int c = 0; c < cols; ++c) {
                int idx = (r + offset) * cols + c;
                if (idx >= (int)matches.size())
                    break;
                auto a = apps[matches[idx]];
                auto exe = a["exe"].toString();
                auto name = a["name"].toString();
                bool isProt = bool(a["protected"]);
                bool active = bool(a["active"]);
                bool hasAudio = bool(a["has_audio"]);
                bool running = bool(a["running"]);

                Box card(rightCol.getX() + c * (cardW + cgap), rightCol.getY() + r * (cardH + cgap), cardW,
                         cardH);
                box(g, card, isProt ? Col(0xff15211e) : Col(0xff171a22), 9,
                    isProt ? okGreen.withAlpha(.58f) : lineSoft);

                drawAppIconBox(g, exe, {card.getX() + 11, card.getCentreY() - 18, 36, 36}, active, true);
                label(g, {card.getX() + 57, card.getY() + 12, card.getWidth() - 118, 21}, name, 14.f, ink,
                      true, Justification::centredLeft);
                String sub = exe;
                if (active)
                    sub += u8(" · Звучит");
                else if (hasAudio)
                    sub += u8(" · Аудио");
                else if (!running)
                    sub += u8(" · Не запущено");
                monoLabel(g, {card.getX() + 57, card.getY() + 34, card.getWidth() - 118, 17}, sub, 11.f,
                          active ? okGreen : dim, false, Justification::centredLeft);

                drawToggleSwitch(g, {card.getRight() - 56, card.getCentreY() - 12, 44, 24}, isProt, okGreen);
                hit(card, "echo_app", 0, 0, exe);
            }
        }
        if (maxOffset > 0)
            drawScrollbar(g, {rightCol.getRight() - 6, rightCol.getY(), 6, rightCol.getHeight()}, offset,
                          visibleRows, totalRows);
    }

    // ==================== CLEAN SETTINGS & PICKER PANEL (Audio / Choices) ====================
    void panel(Graphics &g, Box bounds) {
        auto top = bounds.removeFromTop(56);
        button(g, {top.getX() + 14, top.getY() + 12, 84, 32}, u8("‹  Назад"), "back");
        label(g, top.withTrimmedLeft(114).withTrimmedRight(286), title, 20, ink, true,
              Justification::centredLeft);
        search.setBounds(top.getRight() - 266, top.getY() + 12, 252, 32);
        auto rows = state["rows"];
        std::vector<int> matches;
        for (int i = 0; i < rows.size(); ++i)
            if (filter.isEmpty() || rows[i]["name"].toString().containsIgnoreCase(filter) ||
                rows[i]["value"].toString().containsIgnoreCase(filter))
                matches.push_back(i);
        const int rowH = 48;
        int pageSize = jmax(1, (bounds.getHeight() - 16) / rowH);
        scrollStep = 3;
        maxOffset = jmax(0, (int)matches.size() - pageSize);
        offset = jlimit(0, maxOffset, offset);
        int maxContentW = jmin(960, bounds.getWidth() - 32 - (maxOffset > 0 ? 12 : 0));
        int x = bounds.getX() + (bounds.getWidth() - (maxOffset > 0 ? 12 : 0) - maxContentW) / 2;
        int w = maxContentW;
        if (matches.empty())
            label(g, bounds, u8("Нет совпадений"), 16, dim);
        for (int k = 0; k < pageSize && k + offset < (int)matches.size(); ++k) {
            int index = matches[k + offset];
            auto item = rows[index];
            Box r(x, bounds.getY() + rowH * k, w, 42);
            bool group = item["group"];
            auto valStr = item["value"].toString();
            Col col(0xff000000u | uint32(int(item["colour"])));

            if (group) {
                monoLabel(g, r.reduced(6, 0).withTrimmedTop(10), item["name"].toString().toUpperCase(), 11.5f,
                          col, true, Justification::centredLeft);
                g.setColour(col.withAlpha(.28f));
                g.drawHorizontalLine(r.getBottom() - 2, float(r.getX() + 4), float(r.getRight() - 4));
                continue;
            }

            bool isSelectedChoice = (valStr == u8("Выбрано"));
            box(g, r, isSelectedChoice ? face.interpolatedWith(mint, .14f) : Col(0xff181c24), 8,
                isSelectedChoice ? mint.withAlpha(.65f) : lineSoft);

            if (item["slider"].isArray()) {
                label(g, {r.getX() + 14, r.getY(), w / 2 - 20, r.getHeight()}, item["name"].toString(), 14.f,
                      ink, false, Justification::centredLeft);
                Box right = r.withTrimmedLeft(w / 2).reduced(8, 5);
                auto a = item["slider"];
                double lo = a[0], hi = a[1], v = a[3];
                auto lblBox = right.removeFromRight(76);
                auto track = right.reduced(10, 0);
                SliderWidget sw;
                sw.key = "row:" + String(index);
                sw.kind = SliderWidget::DspSlider;
                sw.hitBounds = track.expanded(6, 2);
                sw.trackBounds = track;
                sw.labelBounds = lblBox;
                sw.repaintBounds = r;
                sw.cmd = "row";
                sw.i = index;
                sw.lo = lo;
                sw.hi = hi;
                sw.step = double(a[2]);
                sw.value = v;
                sw.decimals = 1;
                sw.colour = mint;
                sw.labelFontPx = 13.f;
                sliders.push_back(sw);
            } else if (valStr == u8("Вкл") || valStr == u8("Выкл")) {
                bool on = (valStr == u8("Вкл"));
                label(g, r.withTrimmedLeft(14).withTrimmedRight(74), item["name"].toString(), 14.f, ink,
                      false, Justification::centredLeft);
                drawToggleSwitch(g, {r.getRight() - 58, r.getCentreY() - 12, 46, 24}, on, mint);
                hit(r, "row", index);
            } else if (isSelectedChoice || valStr == u8("Выбрать")) {
                label(g, r.withTrimmedLeft(14).withTrimmedRight(116), item["name"].toString(), 14.f,
                      isSelectedChoice ? ink : dim.brighter(.2f), isSelectedChoice,
                      Justification::centredLeft);
                if (isSelectedChoice) {
                    Box badge(r.getRight() - 102, r.getCentreY() - 12, 90, 24);
                    box(g, badge, mint.withAlpha(.18f), 6, mint.withAlpha(.65f));
                    icon(g, "check", {badge.getX() + 8, badge.getCentreY() - 6, 12, 12}, mint, 2.f);
                    label(g, badge.withTrimmedLeft(20), u8("Выбрано"), 11.5f, mint, true);
                }
                hit(r, "row", index);
            } else if (valStr.endsWith(u8("›"))) {
                String cleanVal = valStr.upToLastOccurrenceOf(u8("›"), false, false).trim();
                int selW = jlimit(180, jmin(380, roundToInt(w * 0.46f)), int(cleanVal.length() * 7.5f) + 52);
                label(g, r.withTrimmedLeft(14).withTrimmedRight(selW + 24), item["name"].toString(), 14.f,
                      ink, false, Justification::centredLeft);
                Box sel(r.getRight() - selW - 8, r.getCentreY() - 15, selW, 30);
                shine(g, sel, Col(0xff252a35), Col(0xff1c2028), 6, lineStrong);
                label(g, sel.withTrimmedLeft(12).withTrimmedRight(24), cleanVal, 12.5f, ink, true,
                      Justification::centredLeft);
                icon(g, "chevronRight", {sel.getRight() - 18, sel.getCentreY() - 6, 12, 12}, dim, 1.6f);
                hit(r, "row", index);
            } else if (valStr.isNotEmpty()) {
                int btnW = jlimit(104, 180, int(valStr.length() * 7.8f) + 32);
                label(g, r.withTrimmedLeft(14).withTrimmedRight(btnW + 24), item["name"].toString(), 14.f,
                      ink, false, Justification::centredLeft);
                Box pill(r.getRight() - btnW - 8, r.getCentreY() - 14, btnW, 28);
                shine(g, pill, Col(0xff282d38), Col(0xff1f232c), 6, lineStrong);
                label(g, pill.reduced(8, 0), valStr, 12.5f, col, true);
                hit(r, "row", index);
            } else {
                label(g, r.reduced(14, 0), item["name"].toString(), 13.5f, col, true,
                      Justification::centredLeft);
            }
        }
        if (maxOffset > 0)
            drawScrollbar(g, {bounds.getRight() - 18, bounds.getY(), 6, bounds.getHeight() - 12}, offset,
                          pageSize, (int)matches.size());
    }

    void rebuild() {
        if (auto *peer = getPeer(); peer && peer->isMinimised()) {
            needsRestore = true;
            return;
        }
        needsRestore = false;
        auto w = getWidth(), h = getHeight();
        if (!w || !h)
            return;
        if (surface.getWidth() != w || surface.getHeight() != h)
            surface = Image(Image::RGB, w, h, false, SoftwareImageType{});
        surface.duplicateIfShared();
        // A linked lane can reach zero mid-drag. Restore capture by key after
        // rebuilding the meter layout, even if the slider indices changed.
        const bool dragging = dragSlider >= 0;
        const int activeSlider = dragging ? dragSlider : focusSlider;
        String activeKey;
        if (isPositiveAndBelow(activeSlider, (int)sliders.size())) {
            const auto &s = sliders[activeSlider];
            if (s.cmd == "fader" || s.cmd == "bus")
                activeKey = s.key;
        }
        actions.clear();
        sliders.clear();
        meters.clear();
        grMeters.clear();
        dragSlider = -1;
        focusSlider = -1;
        eqGraph.active = false;
        eqGraph.dragNode = -1;
        eqGraph.hoverNode = -1;
        compCurveActive = false;

        Graphics g(surface);
        prepareMidiPanel();
        drawWorkspace(g,w,h);
        if (modal) {
            eqGraph.active = compCurveActive = false;
            search.setVisible(false);
            actions.clear();
            sliders.clear();
            meters.clear();
            grMeters.clear();
            g.fillAll(Colours::black.withAlpha(.68f));
            auto rect = getLocalBounds().withSizeKeepingCentre(500, 180);
            box(g, rect, Col(0xff1e2128), 14, lineStrong);
            auto titleArea = rect.reduced(20, 12).removeFromTop(48);
            label(g, titleArea,
                  editor.isVisible() ? String::fromUTF8("Введите значение") : state["confirm"].toString(), 17,
                  ink, true);
            editor.setBounds(rect.getX() + 24, rect.getY() + 65, 452, 38);
            button(g, {rect.getX() + 201, rect.getY() + 122, 122, 36}, String::fromUTF8("Отмена"), "back");
            button(g, {rect.getX() + 331, rect.getY() + 122, 145, 36}, String::fromUTF8("Применить"),
                   "accept", 0, 0, mint);
        }
        if (activeKey.isNotEmpty())
            for (int i = 0; i < (int)sliders.size(); ++i)
                if (sliders[i].key == activeKey) {
                    focusSlider = i;
                    if (dragging)
                        dragSlider = i;
                    break;
                }
        updateMeters(true);
        repaint();
    }

    int findSlider(Point<int> pos) const {
        for (int idx = (int)sliders.size() - 1; idx >= 0; --idx)
            if (sliders[idx].hitBounds.contains(pos) &&
                !(sliders[idx].cmd == "fader" && floatingBox.contains(pos)))
                return idx;
        return -1;
    }

    std::optional<Action> findAction(Point<int> pos) const {
        for (auto it = actions.rbegin(); it != actions.rend(); ++it)
            if (it->bounds.contains(pos))
                return *it;
        return {};
    }

    void updateSliderIndex(int idx, double nextVal) {
        if (idx < 0 || idx >= (int)sliders.size())
            return;
        auto &s = sliders[idx];
        double clamped = jlimit(s.lo, s.hi, std::round(nextVal / s.step) * s.step);
        if (std::abs(s.value - clamped) < 0.00001)
            return;
        s.value = clamped;
        syncSliderIntoState(s.key, clamped);
        focusSlider = idx;
        repaint(s.repaintBounds);
        if (eqGraph.active && (s.key.startsWith("dsp:eq_") || s.key.startsWith("dsp:hpf_") ||
                               s.key == "dsp:deess_freq"))
            repaint(eqGraph.fullBounds);
        if (compCurveActive)
            repaint(compCurveBounds);
        sendSlider(s, clamped);
    }

    int findEqNode(Point<int> pos) const {
        if (!eqGraph.active || !eqGraph.fullBounds.contains(pos) || !state["dspView"].isObject())
            return -1;
        auto params = state["dspView"]["params"];
        if (!params.isObject())
            return -1;
        Point<float> pts[4]{
            {eqGraph.freqToX(double(params["hpf_freq"])), eqGraph.dbToY(0.0)},
            {eqGraph.freqToX(double(params["eq_low_freq"])), eqGraph.dbToY(double(params["eq_low_db"]))},
            {eqGraph.freqToX(double(params["eq_mid_freq"])), eqGraph.dbToY(double(params["eq_mid_db"]))},
            {eqGraph.freqToX(double(params["eq_high_freq"])), eqGraph.dbToY(double(params["eq_high_db"]))},
        };
        int best = -1;
        float bestD = 16.f;
        for (int ni = 0; ni < 4; ++ni) {
            float d = pts[ni].getDistanceFrom(pos.toFloat());
            if (d < bestD) {
                bestD = d;
                best = ni;
            }
        }
        return best;
    }

    void sendDspXy(const String &k1, double v1, const String &k2 = {}, double v2 = 0.0) {
        auto updateLocal = [&](const String &paramKey, double val) {
            String fullKey = "dsp:" + paramKey;
            syncSliderIntoState(fullKey, val);
            for (auto &s : sliders) {
                if (s.key == fullKey) {
                    s.value = val;
                    repaint(s.repaintBounds);
                }
            }
        };
        updateLocal(k1, v1);
        if (k2.isNotEmpty())
            updateLocal(k2, v2);
        if (eqGraph.active)
            repaint(eqGraph.fullBounds);

        auto *obj = new DynamicObject();
        var msg(obj);
        obj->setProperty("cmd", "dsp_xy");
        obj->setProperty("k", k1);
        obj->setProperty("v", v1);
        if (k2.isNotEmpty()) {
            obj->setProperty("k2", k2);
            obj->setProperty("v2", v2);
        }
        dispatchJson(msg);
    }

    void dragEqNodeTo(int node, Point<int> pt) {
        double hz = eqGraph.xToFreq(pt.x);
        double db = eqGraph.yToDb(pt.y);
        if (node == 0) {
            double f = jlimit(20.0, 260.0, std::round(hz));
            sendDspXy("hpf_freq", f);
        } else if (node == 1) {
            double f = jlimit(40.0, 260.0, std::round(hz));
            double g = jlimit(-15.0, 15.0, std::round(db * 2.0) * 0.5);
            sendDspXy("eq_low_freq", f, "eq_low_db", g);
        } else if (node == 2) {
            double f = jlimit(250.0, 5500.0, std::round(hz / 10.0) * 10.0);
            double g = jlimit(-15.0, 15.0, std::round(db * 2.0) * 0.5);
            sendDspXy("eq_mid_freq", f, "eq_mid_db", g);
        } else if (node == 3) {
            double f = jlimit(3000.0, 18000.0, std::round(hz / 50.0) * 50.0);
            double g = jlimit(-15.0, 15.0, std::round(db * 2.0) * 0.5);
            sendDspXy("eq_high_freq", f, "eq_high_db", g);
        }
    }

  public:
    bool canMute() const { return !modal && !bool(state["learn"]) && state["strips"].size() > 0; }
    bool mutedInTray(bool mic) const {
        if (!state["strips"].size()) return false;
        return mic ? bool(state["strips"][0]["stripMuted"]) : bool(state["master"]["stream_muted"]);
    }
    void toggleTrayMute(bool mic) {
        if (canMute()) sendAction({{}, mic ? "button" : "mute", 0, mic ? 2 : 1});
    }
    Mixer() {
#ifndef SONATA_PREVIEW
        loadLook();
#endif
        setOpaque(true);
        setWantsKeyboardFocus(true);
        for (auto *t : {&editor, &search}) {
            addChildComponent(*t);
            t->setColour(TextEditor::backgroundColourId, bg);
            t->setColour(TextEditor::textColourId, ink);
            t->setColour(TextEditor::outlineColourId, edge);
            t->setColour(TextEditor::focusedOutlineColourId, blue);
            t->setFont(FontOptions(14.f));
            t->setIndents(8, 6);
            t->onEscapeKey = [this] { if (!midiEscape()) command("back"); };
        }
        editor.onReturnKey = [this] { command("accept"); };
        search.setTextToShowWhenEmpty(String::fromUTF8("Поиск…"), dim);
        search.onTextChange = [this] {
            filter = search.getText();
            offset = 0;
            rebuild();
        };
    }
    bool start(void *hwnd) {
        engine = sona_start(reinterpret_cast<intptr_t>(hwnd), this, wake);
        return engine != nullptr;
    }
    ~Mixer() override {
        sona_stop(engine);
        cancelPendingUpdate();
    }
    void visibilityChanged() override {
        if (isShowing())
            rebuild();
    }
    void resized() override { rebuild(); }
    bool needsRestore = false;

    void paint(Graphics &g) override {
        if (needsRestore && getPeer() && !getPeer()->isMinimised())
            rebuild();
        g.drawImageAt(surface, 0, 0);

        // The floating master occludes the strips beneath it.
        for (const auto &m : meters) {
            if (g.clipRegionIntersects(m.bounds)) {
                Graphics::ScopedSaveState save(g);
                if (m.stripIndex >= 0 && !floatingBox.isEmpty()) g.excludeClipRegion(floatingBox);
                drawSegmentedMeter(g, m);
            }
        }

        // Dynamic Interactive EQ Curve & Compressor Transfer Curve (clipped)
        if (eqGraph.active && g.clipRegionIntersects(eqGraph.fullBounds))
            drawEqGraphDynamic(g);
        if (compCurveActive && g.clipRegionIntersects(compCurveBounds))
            drawCompCurveDynamic(g);

        // Dynamic DSP Gate LED & Gain Reduction bars (clipped)
        for (const auto &gm : grMeters) {
            bool hitBar = g.clipRegionIntersects(gm.bounds);
            bool hitTxt = !gm.textBounds.isEmpty() && g.clipRegionIntersects(gm.textBounds);
            if (!hitBar && !hitTxt)
                continue;
            if (gm.kind == GrMeter::GateLed) {
                g.setColour(gm.level > 0.5f ? okGreen : Col(0xff252932));
                g.fillEllipse(gm.bounds.reduced(1).toFloat());
            } else {
                Col grCol = gm.kind == GrMeter::LimitGr ? red
                            : gm.kind == GrMeter::DeessGr ? violet
                                                          : hot;
                if (hitBar && gm.level > 0.01f) {
                    if (gm.vertical) {
                        int h = roundToInt(gm.bounds.getHeight() * gm.level);
                        box(g, gm.bounds.withHeight(h), grCol, 2.5f);
                    } else {
                        int w = roundToInt(gm.bounds.getWidth() * gm.level);
                        box(g, gm.bounds.withTrimmedLeft(gm.bounds.getWidth() - w), grCol, 3);
                    }
                }
                if (hitTxt) {
                    String txt = gm.rawDb >= 0.15f ? ("-" + String(gm.rawDb, 1)) : "0.0";
                    monoLabel(g, gm.textBounds, txt, 9.f, gm.rawDb >= 0.15f ? grCol : mutedTxt, true);
                }
            }
        }

        // Dynamic sliders & faders & rotary knobs (clipped - ZERO rebuild on drag!)
        for (const auto &s : sliders) {
            if (g.clipRegionIntersects(s.repaintBounds)) {
                Graphics::ScopedSaveState save(g);
                if (s.cmd == "fader" && !floatingBox.isEmpty()) g.excludeClipRegion(floatingBox);
                drawSliderDynamic(g, s);
            }
        }

        // Dynamic status bar text (clipped)
        drawFxDrag(g);
        if (!statusBounds.isEmpty() && g.clipRegionIntersects(statusBounds))
            monoLabel(g, statusBounds, statusText, 12.f, dim, false, Justification::centredLeft);
    }

    void mouseMove(const MouseEvent &e) override {
        if (masterEdge.contains(e.getPosition()) || masterGrip.contains(e.getPosition())) {
            setMouseCursor(masterEdge.contains(e.getPosition()) ? MouseCursor::LeftRightResizeCursor
                                                              : MouseCursor::DraggingHandCursor);
            return;
        }
        if (eqGraph.active) {
            int hn = findEqNode(e.getPosition());
            if (hn != eqGraph.hoverNode) {
                eqGraph.hoverNode = hn;
                repaint(eqGraph.fullBounds);
            }
            if (hn >= 0) {
                setMouseCursor(MouseCursor::DraggingHandCursor);
                return;
            }
        }
        if (int sIdx = findSlider(e.getPosition()); sIdx >= 0) {
            bool vert = sliders[sIdx].kind == SliderWidget::VerticalFader ||
                        sliders[sIdx].kind == SliderWidget::RotaryKnob;
            setMouseCursor(vert ? MouseCursor::UpDownResizeCursor : MouseCursor::LeftRightResizeCursor);
            return;
        }
        auto a = findAction(e.getPosition());
        setMouseCursor(a ? MouseCursor::PointingHandCursor : MouseCursor::NormalCursor);
    }

    void mouseDown(const MouseEvent &e) override {
        grabKeyboardFocus();
        if (beginMasterDrag(e) || fxPointDown(e.getPosition()))
            return;
        if (eqGraph.active) {
            int eqNode = findEqNode(e.getPosition());
            if (eqNode >= 0) {
                eqGraph.dragNode = eqNode;
                eqGraph.hoverNode = eqNode;
                repaint(eqGraph.fullBounds);
                return;
            }
        }
        if (int sIdx = findSlider(e.getPosition()); sIdx >= 0) {
            auto sCopy = sliders[sIdx];
            if (sCopy.cmd == "fader" && bool(state["learn"])) {
                sendSlider(sCopy, sCopy.value);
                return;
            }
            dragSlider = sIdx;
            focusSlider = sIdx;
            if (sliders[sIdx].kind == SliderWidget::RotaryKnob) {
                dragStartY = e.y;
                dragStartNorm = sliders[sIdx].normFromValue(sliders[sIdx].value);
            } else {
                updateSliderIndex(sIdx, sliders[sIdx].valueFromPoint(e.getPosition()));
            }
            return;
        }
        focusSlider = -1;
        auto a = findAction(e.getPosition());
        if (!a)
            return;
        if (fxRows.size() > 1 && (a->name == "vst_open" || a->name == "rack_select") &&
            fxRowAt(e.getPosition()) >= 0) {
            fxPress = a;
            fxDragging = false;
            return;
        }
        sendAction(*a);
    }

    void mouseDrag(const MouseEvent &e) override {
        if (fxPress) {
            if (fxDragging || e.getDistanceFromDragStart() >= 5)
                dragFx(e.getPosition());
            return;
        }
        if (appearanceOpen && appearanceDrag(e)) return;
        if (moveMaster(e) || fxPointDrag(e.getPosition())) return;
        if (eqGraph.active && eqGraph.dragNode >= 0) {
            dragEqNodeTo(eqGraph.dragNode, e.getPosition());
            return;
        }
        if (dragSlider >= 0 && dragSlider < (int)sliders.size()) {
            const auto &s = sliders[dragSlider];
            if (s.kind == SliderWidget::RotaryKnob) {
                double sens = e.mods.isShiftDown() ? 460.0 : 145.0;
                double nextNorm = jlimit(0.0, 1.0, dragStartNorm + double(dragStartY - e.y) / sens);
                updateSliderIndex(dragSlider, s.valueFromNorm(nextNorm));
            } else {
                updateSliderIndex(dragSlider, s.valueFromPoint(e.getPosition()));
            }
        }
    }

    void mouseDoubleClick(const MouseEvent &e) override {
        if (eqGraph.active) {
            int eqNode = findEqNode(e.getPosition());
            if (eqNode == 0) {
                sendDspXy("hpf_freq", 80.0);
                return;
            } else if (eqNode == 1) {
                sendDspXy("eq_low_freq", 100.0, "eq_low_db", 0.0);
                return;
            } else if (eqNode == 2) {
                sendDspXy("eq_mid_freq", 1200.0, "eq_mid_db", 0.0);
                return;
            } else if (eqNode == 3) {
                sendDspXy("eq_high_freq", 7500.0, "eq_high_db", 0.0);
                return;
            }
        }
        if (int sIdx = findSlider(e.getPosition()); sIdx >= 0 && !bool(state["learn"])) {
            if (sliders[sIdx].kind == SliderWidget::RotaryKnob || sliders[sIdx].cmd == "gain"
                || sliders[sIdx].cmd == "fader" || sliders[sIdx].cmd == "bus") {
                updateSliderIndex(sIdx, sliders[sIdx].defaultVal);
            }
        }
    }

    void mouseUp(const MouseEvent &e) override {
        if (fxPress) releaseFx(e.getPosition());
        fxPointIndex = -1;
        if (masterDrag != 0) { masterDrag = 0; saveLook(); }
        dragSlider = -1;
        if (eqGraph.dragNode >= 0) {
            eqGraph.dragNode = -1;
            repaint(eqGraph.fullBounds);
        }
    }

    void mouseWheelMove(const MouseEvent &e, const MouseWheelDetails &wheel) override {
        if (modal || wheel.deltaY == 0)
            return;
        int n = wheel.deltaY > 0 ? 1 : -1;
        if ((page == "Dsp" || page == "Plugins") && fxList.contains(e.getPosition())) {
            if (int(fxRows.size()) > fxPageSize) {
                fxAction({{}, "rack_page", -n});
                if (fxPress) dragFx(e.getPosition());
            }
            return;
        }
        if (eqGraph.active && findEqNode(e.getPosition()) == 2 && state["dspView"].isObject()) {
            double curQ = double(state["dspView"]["params"]["eq_mid_q"]);
            double nextQ = jlimit(0.2, 6.0, std::round((curQ + n * 0.2) * 10.0) / 10.0);
            sendDspXy("eq_mid_q", nextQ);
            return;
        }
        if (int sIdx = findSlider(e.getPosition()); sIdx >= 0 && !bool(state["learn"])) {
            const auto &s = sliders[sIdx];
            if (s.kind == SliderWidget::RotaryKnob && s.logarithmic && !e.mods.isShiftDown()) {
                double nextNorm = jlimit(0.0, 1.0, s.normFromValue(s.value) + n * 0.03);
                updateSliderIndex(sIdx, s.valueFromNorm(nextNorm));
            } else {
                double mul = e.mods.isShiftDown() ? 1.0 : (s.cmd == "fader" ? 2.0 : 1.0);
                updateSliderIndex(sIdx, s.value + n * s.step * mul);
            }
            return;
        }
        if (inPanel && maxOffset > 0) {
            int next = jlimit(0, maxOffset, offset - n * scrollStep);
            if (next != offset) {
                offset = next;
                rebuild();
            }
        }
    }

    bool keyPressed(const KeyPress &k) override {
        if (k == KeyPress::escapeKey) {
            if (fxPress) { fxPress.reset(); repaint(); return true; }
            if (midiEscape()) return true;
            if (appearanceOpen) return appearanceAction({{}, "look.close"});
            if (channelPopup >= 0) {channelPopup = -1; rebuild(); return true;}
            if (!floatingBox.isEmpty() && !inPanel && !modal) return surfaceAction({{}, "hideMaster"});
            command("back");
            return true;
        }
        if (focusSlider >= 0 && focusSlider < (int)sliders.size() &&
            (k == KeyPress::upKey || k == KeyPress::downKey || k == KeyPress::rightKey ||
             k == KeyPress::leftKey)) {
            int dir = (k == KeyPress::upKey || k == KeyPress::rightKey) ? 1 : -1;
            updateSliderIndex(focusSlider, sliders[focusSlider].value + dir * sliders[focusSlider].step);
            return true;
        }
        return false;
    }
#ifdef SONATA_PREVIEW
#include "Preview.inc"
#endif
};

#ifndef SONATA_PREVIEW
#include "Desktop.inc"
#endif
} // namespace
#ifndef SONATA_PREVIEW
START_JUCE_APPLICATION(SonaApp)
#endif
