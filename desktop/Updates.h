#pragma once
#include <juce_core/juce_core.h>
#include <atomic>
#include "SonataVersion.h"

namespace updates {
using juce::String;
using juce::File;
struct Release {
    String version, notes, digest;
    int64_t size = 0;
    String installer() const { return "Sonata-Setup-" + version + "-x64.exe"; }
};
struct Result {
    Release release;
    String error;
    File setup;
};
Result check();
Result download(const Release&, const std::atomic<bool>&);
bool launch(const Result&);
bool due(int64_t now, int64_t last);
}
