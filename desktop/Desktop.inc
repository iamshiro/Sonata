static File profileFolder() {
    return File::getSpecialLocation(File::userApplicationDataDirectory).getChildFile("Sonata");
}

class Tray final : public SystemTrayIconComponent {
  public:
    std::function<void()> open, menu;
    void mouseDoubleClick(const MouseEvent &e) override {
        if (!e.mods.isPopupMenu()) open();
    }
    void mouseDown(const MouseEvent &e) override {
        if (e.mods.isPopupMenu()) menu();
    }
};

class MainWindow final : public DocumentWindow, private Timer {
    const String runKey = R"(HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run\Sonata)";
    const File settings = profileFolder().getChildFile("window.json");
    const File profile = profileFolder().getChildFile("sonata.json");
    const File exe = File::getSpecialLocation(File::currentExecutableFile);
    Tray tray;
    Mixer *app = nullptr;
    bool background = false, closeToTray = false, remember = true, started = false;
    String startup() const { return exe.getFullPathName().quoted() + " --startup"; }
    void warn(String s) {
        Logger::writeToLog(s);
        AlertWindow::showMessageBoxAsync(MessageBoxIconType::WarningIcon, "Sonata", s);
    }
    void save() {
        auto* obj = new DynamicObject();
        var data(obj);
        obj->setProperty("autoUpdates", autoUpdates);
        obj->setProperty("lastCheck", lastCheck);
        obj->setProperty("background", background);
        obj->setProperty("closeToTray", closeToTray);
        obj->setProperty("remember", remember);
        obj->setProperty("top", isAlwaysOnTop());
        if (remember) obj->setProperty("bounds", getWindowStateAsString());
        if (!settings.replaceWithText(JSON::toString(data)))
            warn(u8("Не удалось сохранить параметры окна"));
    }
    #include "UpdateMenu.inc"
    void menu() {
        PopupMenu m;
        m.addItem(1, u8("Открыть Sonata"));
        m.addItem(2, u8("Свернуть в трей"));
        m.addSeparator();
        m.addItem(13, u8("Заглушить канал микрофона"), app->canMute(), app->mutedInTray(true));
        m.addItem(14, u8("Заглушить Stream Mix"), app->canMute(), app->mutedInTray(false));
        m.addSectionHeader(u8("Основные"));
        bool enabled = WindowsRegistry::getValue(runKey) == startup();
        m.addItem(3, u8("Запускать вместе с Windows"), true, enabled);
        m.addItem(4, u8("При входе запускать в трее"), enabled, background);
        m.addItem(5, u8("При закрытии сворачивать в трей"), true, closeToTray);
        m.addItem(6, u8("Запоминать положение окна"), true, remember);
        m.addItem(7, u8("Поверх остальных окон"), true, isAlwaysOnTop());
        m.addSectionHeader(u8("Профиль микшера"));
        m.addItem(8, u8("Открыть папку настроек и журнала"));
        m.addItem(9, u8("Экспортировать…"), profile.existsAsFile());
        m.addItem(10, u8("Импортировать…"));
        m.addItem(11, u8("Сбросить профиль…"));
        m.addSeparator();
        m.addSectionHeader(u8("Обновления · Sonata ") + SONATA_VERSION);
        m.addItem(15, downloading ? u8("Загрузка обновления…") : updateJob.valid() ?
            u8("Проверка…") : u8("Проверить обновления"), !updateJob.valid() && !asking);
        m.addItem(16, u8("Проверять автоматически"), true, autoUpdates);
        m.addSeparator();
        m.addItem(12, u8("Выйти из Sonata"));
        m.showMenuAsync(PopupMenu::Options(), [self = Component::SafePointer<MainWindow>(this), enabled](int id) {
            if (self && id) self->select(id, enabled);
        });
    }
    void select(int id, bool enabled) {
        switch (id) {
            case 1: reveal(); return;
            case 2: setVisible(false); return;
            case 3:
                if (!(enabled ? WindowsRegistry::deleteValue(runKey) : WindowsRegistry::setValue(runKey, startup())))
                    warn(u8("Windows не удалось изменить автозагрузку"));
                return;
            case 4: background = !background; break;
            case 5: closeToTray = !closeToTray; break;
            case 6: remember = !remember; break;
            case 7: setAlwaysOnTop(!isAlwaysOnTop()); break;
            case 8: profileFolder().startAsProcess(); return;
            case 9: {
                reveal();
                FileChooser chooser(u8("Экспорт сохранённого профиля"),
                    File::getSpecialLocation(File::userDocumentsDirectory).getChildFile("Sonata.json"), "*.json");
                if (chooser.browseForFileToSave(true) && !profile.copyFileTo(chooser.getResult()))
                    warn(u8("Не удалось сохранить файл"));
                return;
            }
            case 10: case 11: {
                reveal();
                String data = "{}";
                if (id == 10) {
                    FileChooser chooser(u8("Выберите доверенный профиль Sonata"), {}, "*.json");
                    if (!chooser.browseForFileToOpen()) return;
                    data = chooser.getResult().loadFileAsString();
                    if (!sona_valid_profile(data.toRawUTF8())) {
                        warn(u8("Файл не является профилем Sonata версии 2"));
                        return;
                    }
                }
                if (!AlertWindow::showOkCancelBox(MessageBoxIconType::WarningIcon, "Sonata",
                    id == 10 ? u8("Заменить профиль и закрыть Sonata? При следующем запуске могут загружаться плагины из файла. Используйте только доверенные профили.")
                             : u8("Вернуть настройки звука и MIDI по умолчанию и закрыть Sonata?"),
                    u8("Продолжить"), u8("Отмена"))) return;
                if (!profileFolder().getChildFile("pending.json").replaceWithText(data, false, false, nullptr)) {
                    warn(u8("Не удалось записать профиль")); return;
                }
                JUCEApplication::quit(); return;
            }
            case 13: case 14: app->toggleTrayMute(id == 13); return;
            case 15: checkUpdates(true); return;
            case 16:
                autoUpdates = !autoUpdates;
                if (autoUpdates && !updateJob.valid()) startTimer(1000);
                break;
            case 12: JUCEApplication::quit(); return;
        }
        save();
    }
  public:
    std::optional<updates::Result> pendingInstaller;
    MainWindow() : DocumentWindow("Sonata Studio Mixer", bg, allButtons) {
        setUsingNativeTitleBar(true);
        const auto args = JUCEApplication::getCommandLineParameterArray();
        if (auto *peer = getPeer(); peer && !args.contains("--direct2d"))
            peer->setCurrentRenderingEngine(0);
        setResizable(true, true);
        setResizeLimits(940, 690, 4096, 2400);
        app = new Mixer();
        setContentOwned(app, false);
        auto area = Desktop::getInstance().getDisplays().getPrimaryDisplay()->userArea;
        centreWithSize(jlimit(1030, 1440, roundToInt(area.getWidth() * .88)),
                       jlimit(690, 880, roundToInt(area.getHeight() * .86)));
        auto prefs = JSON::parse(settings);
        autoUpdates = prefs.getProperty("autoUpdates", true);
        lastCheck = static_cast<juce::int64>(prefs["lastCheck"]);
        background = prefs["background"];
        closeToTray = prefs["closeToTray"];
        remember = prefs.getProperty("remember", true);
        if (remember && prefs["bounds"].toString().isNotEmpty())
            restoreWindowStateFromString(prefs["bounds"].toString());
        setAlwaysOnTop(prefs["top"]);
        applyDarkTitleBar(getWindowHandle());
        if (!(started = app->start(getWindowHandle()))) { JUCEApplication::quit(); return; }
        auto image = ImageFileFormat::loadFrom(exe.getSiblingFile("tray.png"));
        if (!image.isValid()) {
            image = Image(Image::ARGB, 32, 32, true);
            Graphics g(image);
            g.fillAll(mint);
            g.setColour(bg);
            g.setFont(24.f);
            g.drawText("S", image.getBounds(), Justification::centred);
        }
        tray.open = [this] { reveal(); };
        tray.menu = [this] { menu(); };
        tray.setIconImage(image, {});
        tray.setIconTooltip("Sonata Studio Mixer");
        if (args.contains("--safe-mode")) setName(u8("Sonata · Без автозагрузки VST3"));
        setVisible(!(background && args.contains("--startup")));
        if (!args.contains("--safe-mode")) startTimer(5000);
    }
    ~MainWindow() override {
        stopTimer();
        cancelUpdate = true;
        if (started) save();
        clearContentComponent();
    }
    void reveal() { setVisible(true); setMinimised(false); toFront(true); }
    void closeButtonPressed() override {
        if (closeToTray) setVisible(false);
        else JUCEApplication::quit();
    }
};

class SonaApp final : public JUCEApplication {
    std::unique_ptr<MainWindow> window;
    std::unique_ptr<FileLogger> log;
  public:
    const String getApplicationName() override { return "Sonata"; }
    const String getApplicationVersion() override { return SONATA_VERSION; }
    bool moreThanOneInstanceAllowed() override {
        return getCommandLineParameterArray()[0] == "--probe-vst3";
    }
    void anotherInstanceStarted(const String &args) override {
        if (window && !args.contains("--startup")) window->reveal();
    }
    void initialise(const String &) override {
        if (sona_probe()) { quit(); return; }
        auto dir = profileFolder();
        if (dir.createDirectory().failed() || !dir.hasWriteAccess()) {
            AlertWindow::showMessageBox(MessageBoxIconType::WarningIcon, "Sonata",
                u8("Нет доступа к папке настроек ") + dir.getFullPathName());
            quit(); return;
        }
        log = std::make_unique<FileLogger>(dir.getChildFile("sonata.log"), "Sonata " SONATA_VERSION, 131072);
        Logger::setCurrentLogger(log.get());
        window = std::make_unique<MainWindow>();
    }
    void shutdown() override {
        auto setup = window ? window->pendingInstaller : std::nullopt;
        window.reset();
        if (setup && !updates::launch(*setup))
            AlertWindow::showMessageBox(MessageBoxIconType::WarningIcon, "Sonata",
                u8("Не удалось запустить проверенный установщик. Откройте Sonata и повторите обновление."));
        Logger::setCurrentLogger(nullptr);
        log.reset();
    }
};
