# KakaoTalk AdBlock

KakaoTalk AdBlock is a utility for KakaoTalk on Windows.
It hides the bottom banner in Friends, Chats, and KakaoTalk's lock screen. It runs without administrator privileges and leaves the KakaoTalk executable untouched.

## Quick start

Download `KakaoTalkAdBlock.exe` from [Releases](https://github.com/tdh8316/KakaoTalkAdBlock/releases) and run it from a permanent folder.
The single executable includes the [MIT license](LICENSE) and third-party notices. No installation or additional downloads are required.

The interface is in Korean. The steps below include the on-screen labels.

1. Open KakaoTalk AdBlock and click the switch next to **하단 광고 차단** (Block bottom banner). If KakaoTalk isn't running, the app waits for it to start.
2. Look for **광고 차단 중** (Blocking active). Now the banner is hidden in KakaoTalk's Friends, Chats, and lock screen.
3. Close the settings window to keep the app running in the system tray. Click its tray icon to reopen settings.

Turn the switch off to restore the original layout, including ads.
To restore the layout and quit in one step, select **복원 후 종료** (Restore and exit).
The app remembers your setting the next time you open it.

## Compatibility and troubleshooting

The app targets x64 Windows.
After a KakaoTalk update, compatibility checks run automatically.
A compatibility notice may appear once per version.

- **Banner still visible?** Open the main list, make the window a little taller, and select **진단** (Diagnostics). The app leaves the window unchanged if it can't verify the executable or distinguish the banner from the list.
- **Layout didn't return to normal?** Select **복구 안내** (Recovery help). If the problem persists, quit KakaoTalk from the system tray and reopen it.

## Privacy

The app does not collect chat messages or keystrokes, and diagnostics stay on your PC.
