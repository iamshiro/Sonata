#include "Updates.h"
#include <windows.h>
#include <winhttp.h>
#include <bcrypt.h>
#include <array>
#include <optional>
#include <stdexcept>

namespace updates {
using namespace juce;
using Version = std::array<int, 3>;
constexpr auto repo = "iamshiro/Sonata";
constexpr int64_t maxSetup = 128 * 1024 * 1024;
static String ru(const char* v) { return String::fromUTF8(v); }
static void require(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}
bool due(int64_t now, int64_t last) {
    return last <= 0 || last > now || now - last >= 86400000;
}

static std::optional<Version> parseVersion(String s) {
    auto parts = StringArray::fromTokens(s, ".", "");
    if (parts.size() != 3) return {};
    Version v{};
    for (int i = 0; i < 3; ++i) {
        const auto& p = parts[i];
        if (p.isEmpty() || p.length() > 5 || !p.containsOnly("0123456789")
            || (p.length() > 1 && p.startsWithChar('0')) || p.getIntValue() > 65535) return {};
        v[i] = p.getIntValue();
    }
    return v;
}

static String pathFor(const Release& r) {
    return String("/") + repo + "/releases/download/v" + r.version + "/" + r.installer();
}

Result parseRelease(const var& data, String current) {
    Result out;
    auto& r = out.release;
    const auto tag = data["tag_name"].toString();
    if (!data["draft"].isBool() || !data["prerelease"].isBool() || bool(data["draft"])
        || bool(data["prerelease"]) || !tag.startsWithChar('v'))
        return {{}, ru("GitHub не вернул стабильный релиз.")};
    auto next = parseVersion(tag.substring(1)), local = parseVersion(current);
    if (!next || !local) return {{}, ru("Некорректный номер версии.")};
    if (*next <= *local) return out;
    r.version = tag.substring(1);
    r.notes = data["body"].toString().trim().substring(0, 650);
    if (auto* assets = data["assets"].getArray()) {
        for (auto& asset : *assets) {
            if (asset["name"].toString() != r.installer() ||
                asset["browser_download_url"].toString() != "https://github.com" + pathFor(r)) continue;
            const auto digest = asset["digest"].toString().toLowerCase();
            r.size = static_cast<juce::int64>(asset["size"]);
            if (r.size <= 0 || r.size > maxSetup || !digest.startsWith("sha256:")
                || digest.length() != 71 || !digest.substring(7).containsOnly("0123456789abcdef")) break;
            r.digest = digest.substring(7);
            return out;
        }
    }
    return {{}, ru("В релизе нет подходящего установщика с SHA-256.")};
}

using Internet = std::unique_ptr<void, decltype(&WinHttpCloseHandle)>;
struct Response { int status; MemoryBlock body; };
static Response get(String host, String path, size_t limit, const std::atomic<bool>* cancel = nullptr) {
    Internet session(WinHttpOpen(L"Sonata-Updater", WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        nullptr, nullptr, 0), WinHttpCloseHandle);
    const auto net = "Нет связи с GitHub. Проверьте подключение и повторите попытку.";
    require(session && WinHttpSetTimeouts(session.get(), 4000, 5000, 5000, 8000), net);
    const auto start = GetTickCount64();
    for (int hop = 0; hop < 3; ++hop) {
        Internet conn(WinHttpConnect(session.get(), host.toWideCharPointer(), 443, 0), WinHttpCloseHandle);
        require(bool(conn), net);
        Internet request(WinHttpOpenRequest(conn.get(), L"GET", path.toWideCharPointer(), nullptr,
            nullptr, nullptr, WINHTTP_FLAG_SECURE), WinHttpCloseHandle);
        auto h = request.get();
        DWORD redirect = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        require(h && WinHttpSetOption(h, WINHTTP_OPTION_REDIRECT_POLICY, &redirect, sizeof(redirect))
            && WinHttpSendRequest(h, nullptr, 0, nullptr, 0, 0, 0) && WinHttpReceiveResponse(h, nullptr), net);
        DWORD status = 0, n = sizeof(status);
        require(WinHttpQueryHeaders(h, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            nullptr, &status, &n, nullptr), net);
        if (cancel && (status == 302 || status == 301 || status == 307 || status == 308)) {
            wchar_t location[8192] = {};
            n = sizeof(location);
            require(WinHttpQueryHeaders(h, WINHTTP_QUERY_LOCATION, nullptr, location, &n, nullptr), net);
            String link(location);
            host = link.fromFirstOccurrenceOf("https://", false, false).upToFirstOccurrenceOf("/", false, false);
            require(link.startsWith("https://" + host + "/") &&
                (host == "release-assets.githubusercontent.com" || host == "objects.githubusercontent.com"),
                "Неизвестный адрес загрузки. Установка отменена.");
            path = link.substring(8 + host.length());
            continue;
        }
        Response response{static_cast<int>(status), {}};
        if (status != 200) return response;
        MemoryOutputStream sink(response.body, false);
        char chunk[65536];
        for (;;) {
            DWORD read = 0;
            require((!cancel || !cancel->load()) && GetTickCount64() - start < 120000 && WinHttpReadData(h, chunk, sizeof(chunk), &read), net);
            if (!read) break;
            require(sink.getDataSize() + read <= limit && sink.write(chunk, read), "Превышен размер файла.");
        }
        sink.flush();
        return response;
    }
    throw std::runtime_error(net);
}

static var api(String endpoint) {
    auto res = get("api.github.com", "/repos/" + String(repo) + endpoint, 1024 * 1024);
    if (res.status == 404) throw std::runtime_error("Репозиторий или стабильный релиз пока недоступен.");
    require(res.status == 200, "GitHub временно не отвечает или исчерпан лимит запросов.");
    return JSON::parse(String::fromUTF8(static_cast<const char*>(res.body.getData()), int(res.body.getSize())));
}

Result check() {
    try {
        auto metadata = api("");
        // Pin the account even if the repository name is reused after a rename.
        require(metadata["full_name"].toString() == repo && int(metadata["owner"]["id"]) == 57325337,
            "Не удалось подтвердить владельца репозитория.");
        return parseRelease(api("/releases/latest"), SONATA_VERSION);
    } catch (const std::exception& e) { return {{}, ru(e.what())}; }
}

bool matches(const MemoryBlock& bytes, const Release& r) {
    if (r.size <= 0 || r.size > maxSetup || bytes.getSize() != size_t(r.size)) return false;
    unsigned char hash[32];
    BCRYPT_ALG_HANDLE alg = nullptr;
    if (BCryptOpenAlgorithmProvider(&alg, BCRYPT_SHA256_ALGORITHM, nullptr, 0) < 0) return false;
    auto status = BCryptHash(alg, nullptr, 0, (PUCHAR)bytes.getData(), ULONG(bytes.getSize()), hash, sizeof(hash));
    BCryptCloseAlgorithmProvider(alg, 0);
    return status >= 0 && String::toHexString(hash, sizeof(hash), 0).equalsIgnoreCase(r.digest);
}

Result download(const Release& r, const std::atomic<bool>& cancel) {
    try {
        auto res = get("github.com", pathFor(r), size_t(r.size), &cancel);
        require(res.status == 200 && matches(res.body, r), "Установщик не прошёл проверку SHA-256. Обновление отменено.");
        File folder = File::getSpecialLocation(File::tempDirectory).getChildFile("Sonata-" + Uuid().toString());
        File setup = folder.getChildFile(r.installer());
        require(folder.createDirectory().wasOk() && setup.replaceWithData(res.body.getData(), res.body.getSize()),
                "Не удалось сохранить установщик.");
        return {r, {}, setup};
    } catch (const std::exception& e) { return {{}, ru(e.what())}; }
}

// Called after the engine has stopped and released the installer's AppMutex.
bool launch(const Result& ready) {
    auto path = ready.setup.getFullPathName();
    HANDLE lock = CreateFileW(path.toWideCharPointer(), GENERIC_READ, FILE_SHARE_READ, nullptr,
                              OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (lock == INVALID_HANDLE_VALUE) return false;
    MemoryBlock data;
    bool ok = false;
    if (ready.setup.getSize() == ready.release.size && ready.setup.loadFileAsData(data) && matches(data, ready.release)) {
        auto dir = File::getSpecialLocation(File::currentExecutableFile).getParentDirectory().getFullPathName();
        auto command = (path.quoted() + " /SILENT /NORESTART /SONATAUPDATE=1 /DIR=" + dir.quoted());
        STARTUPINFOW si{};
        si.cb = sizeof(si);
        PROCESS_INFORMATION pi{};
        std::wstring args(command.toWideCharPointer());
        ok = CreateProcessW(path.toWideCharPointer(), args.data(), nullptr, nullptr, FALSE, 0, nullptr,
                            dir.toWideCharPointer(), &si, &pi) != 0;
        if (ok) { CloseHandle(pi.hThread); CloseHandle(pi.hProcess); }
    }
    CloseHandle(lock);
    return ok;
}
}
