    bool autoUpdates = true, manualCheck = false, downloading = false, asking = false;
    juce::int64 lastCheck = 0;
    std::atomic<bool> cancelUpdate{false};
    std::future<updates::Result> updateJob;

    void checkUpdates(bool manual) {
        if (updateJob.valid() || asking) return;
        manualCheck = manual;
        downloading = false;
        lastCheck = Time::currentTimeMillis();
        save();
        updateJob = std::async(std::launch::async, updates::check);
        startTimer(300);
    }

    void timerCallback() override {
        if (!updateJob.valid()) {
            startTimer(60000);
            if (autoUpdates && !asking && updates::due(Time::currentTimeMillis(), lastCheck))
                checkUpdates(false);
            return;
        }
        if (updateJob.wait_for(std::chrono::milliseconds(0)) != std::future_status::ready) return;
        startTimer(60000);
        const auto result = updateJob.get();
        bool installing = downloading;
        downloading = false;
        if (!installing && !manualCheck && !autoUpdates) return;
        if (result.error.isNotEmpty()) {
            if (manualCheck || installing) warn(result.error);
            else Logger::writeToLog("GitHub: " + result.error);
            return;
        }
        if (installing) {
            pendingInstaller = result;
            JUCEApplication::quit();
            return;
        }
        const auto release = result.release;
        if (release.version.isEmpty()) {
            if (manualCheck) AlertWindow::showMessageBoxAsync(MessageBoxIconType::InfoIcon,
                "Sonata " SONATA_VERSION, u8("Установлена актуальная версия."));
            return;
        }
        asking = true;
        String message = u8("Установлена версия ") + SONATA_VERSION + ".\n\n";
        if (release.notes.isNotEmpty()) message += release.notes + "\n\n";
        message += u8("После загрузки Sonata перезапустится. Звук ненадолго прервётся. Настройки сохранятся.");
        AlertWindow::showOkCancelBox(MessageBoxIconType::InfoIcon, u8("Доступна Sonata ") + release.version,
            message, u8("Скачать и установить"), u8("Позже"), nullptr,
            ModalCallbackFunction::create([self = Component::SafePointer<MainWindow>(this), release](int ok) {
                if (!self) return;
                self->asking = false;
                if (ok != 1) return;
                self->downloading = true;
                self->updateJob = std::async(std::launch::async, updates::download, release,
                                            std::cref(self->cancelUpdate));
                self->startTimer(300);
            }));
    }
