// Build with the SonataPreview target. No native window, Rust session or device is started.
// Run from juce-console after generating build/preview-fixtures.json.
#include <iostream>
#define SONATA_PREVIEW 1
#include "Main.cpp"

int main(int argc, char **argv) {
    juce::ScopedJuceInitialiser_GUI juceScope;
    const auto folder = juce::File::getCurrentWorkingDirectory().getChildFile("build");
    const auto input = folder.getChildFile("preview-fixtures.json");
    const auto views = juce::JSON::parse(input.loadFileAsString());
    if (!views.isObject()) {
        std::cerr << "Missing or invalid fixtures: " << input.getFullPathName().toRawUTF8() << '\n';
        return 2;
    }

    struct Scene {
        const char *name;
        const char *fixture;
        int width = 1280, height = 800;
    };
    const Scene scenes[]{{"mixer", "mixer"},
                         {"routing", "routing"},
                         {"midi", "midi"},
                         {"dsp", "dsp"},
                         {"compressor", "dsp"},
                         {"vst3", "dsp"},
                         {"channel", "mixer"},
                         {"eq", "dsp"},
                         {"midi-options", "midi"},
                         {"midi-conflict", "midi"},
                         {"nine", "mixer", 940, 662},
                         {"source", "source"},
                         {"apps", "apps"},
                         {"audio", "audio"},
                         {"echo", "echo"},
                         {"masterfx", "masterfx"},
                         {"bottom", "mixer"},
                         {"narrow", "mixer", 940, 662},
                         {"wide", "mixer", 1600, 940},
                         {"appearance", "mixer"},
                         {"appearance-rgb", "mixer"},
                         {"floating", "mixer"}};
    juce::StringArray requested(argv + 1, argc - 1);
    bool passed = true;
    for (const auto &scene : scenes) {
        if (argc > 1 && !requested.contains(scene.name))
            continue;
        requested.removeString(scene.name);
        auto view = views[juce::Identifier(scene.fixture)].clone();
        if (!view["strips"].isArray() || view["strips"].size() == 0) {
            std::cerr << scene.name << ": missing view or strips for fixture " << scene.fixture << '\n';
            passed = false;
            continue;
        }
        if (juce::String(scene.name) == "nine") {
            auto strips = view["strips"];
            while (strips.size() < 9) {
                auto channel = strips[strips.size() - 1].clone();
                channel.getDynamicObject()->setProperty("key", "ch" + juce::String(strips.size() - 1));
                channel.getDynamicObject()->setProperty("name", "Line " + juce::String(strips.size()));
                strips.append(channel);
            }
            view.getDynamicObject()->setProperty("strips", strips);
        }
        if (juce::String(scene.name) == "vst3") {
            // Test the catalog and loaded slot actions without discovering or running any plugins.
            auto *dsp = view["dspView"].getDynamicObject();
            dsp->setProperty("vstCatalog", juce::JSON::parse(R"([
                {"name":"Studio Reverb","vendor":"Demo","cid_hex":"demo-a"},
                {"name":"Tape Delay","vendor":"Demo","cid_hex":"demo-b"},
                {"name":"Stereo Width","vendor":"Demo","cid_hex":"demo-c"}
            ])"));
            dsp->setProperty("vstLoaded", juce::JSON::parse(R"([
                {"info":{"name":"Tape Delay"},"slot_id":"slot-1","bypassed":false},
                {"info":{"name":"Stereo Width"},"slot_id":"slot-2","bypassed":true}
            ])"));
            view["dspView"]["params"].getDynamicObject()->setProperty("fx_order", juce::JSON::parse(R"([
                "hpf_enabled","slot-1","gate_enabled","eq_enabled","deess_enabled","comp_enabled",
                "slot-2","limit_enabled"
            ])"));
            view["strips"][0].getDynamicObject()->setProperty("plugins", 2);
        }
        Mixer mixer;
        const auto png = folder.getChildFile(juce::String(scene.name) + ".png");
        if (!mixer.previewScene(view, png, scene.name, scene.width, scene.height))
            passed = false;
    }
    if (!requested.isEmpty()) {
        std::cerr << "Unknown scenes: " << requested.joinIntoString(", ").toRawUTF8() << '\n';
        return 2;
    }
    return passed ? 0 : 1;
}
