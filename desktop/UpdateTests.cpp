#include "Updates.h"
#include <iostream>

namespace updates {
Result parseRelease(const juce::var&, String);
bool matches(const juce::MemoryBlock&, const Release&);
}
#define VERIFY(x) do { if (!(x)) { std::cerr << "Failed at " << __LINE__ << ": " #x "\n"; return 1; } } while (false)
int main() {
    using namespace juce;
    using namespace updates;
    auto doc = JSON::parse(R"({
        "tag_name":"v1.10.0","draft":false,"prerelease":false,"body":"Changes",
        "assets":[{"name":"Sonata-Setup-1.10.0-x64.exe","size":3,
          "browser_download_url":"https://github.com/iamshiro/Sonata/releases/download/v1.10.0/Sonata-Setup-1.10.0-x64.exe",
          "digest":"sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}]
    })");
    auto result = parseRelease(doc, "1.9.9");
    VERIFY(result.error.isEmpty() && result.release.version == "1.10.0");
    VERIFY(result.release.notes == "Changes");
    VERIFY(matches(MemoryBlock("abc", 3), result.release));
    VERIFY(!matches(MemoryBlock("abd", 3), result.release));
    VERIFY(!matches(MemoryBlock("abc", 2), result.release));
    VERIFY(parseRelease(doc, "1.10.0").release.version.isEmpty());
    VERIFY(parseRelease(doc, "2.0.0").release.version.isEmpty());
    for (auto k : {"draft", "prerelease"}) {
        doc.getDynamicObject()->setProperty(k, true);
        VERIFY(parseRelease(doc, "1.0.0").error.isNotEmpty());
        doc.getDynamicObject()->setProperty(k, false);
    }
    for (auto k : {"1.1.0", "v2.0.0-beta", "v1.1", "v1.1.01", "v1.1.65536", "v1.0.0/../"}) {
        doc.getDynamicObject()->setProperty("tag_name", k);
        VERIFY(parseRelease(doc, "1.0.0").error.isNotEmpty());
    }
    doc.getDynamicObject()->setProperty("tag_name", "v1.10.0");
    auto asset = doc["assets"][0].getDynamicObject();
    for (auto k : {"browser_download_url","name","digest","size"}) {
        auto old = asset->getProperty(k);
        asset->setProperty(k, "invalid");
        VERIFY(parseRelease(doc, "1.0.0").error.isNotEmpty());
        asset->setProperty(k, old);
    }
    VERIFY(due(100, 0) && due(100, 101));
    VERIFY(!due(86400000, 1) && due(86400001, 1));
    std::cout << "Update checks passed for " << SONATA_VERSION << "\n";
}
