# Registering Kyumus as a Cast receiver

Kyumus casts audio with Google's default receiver today. A Kyumus screen on the TV (the cover in its colours, lyrics) needs a receiver of Kyumus's own, a small web page the TV loads. Google only lets a TV load a receiver registered in the Google Cast SDK Developer Console. Until it is published, only registered test devices can use it.

This is what to do in the console. When you're done, send back the **application ID** (step 2). Nothing else from the console is needed in the code.

Sources: Google's [Cast registration guide](https://developers.google.com/cast/docs/registration) and [Android TV troubleshooting](https://developers.google.com/cast/docs/android_tv_receiver/troubleshooting) (checked 2026-12-18; the console's wording may have moved since).

## Before you start

- **The Google account matters.** The console's email address can't be changed once the developer account exists. Use the account you mean to keep for Kyumus.
- **The fee** is US$5, one-off and non-refundable. The console asks for it while creating the developer account.
- **The TV** (the TCL "Smart TV Pro") must be on, on the same Wi-Fi as the computer you use.
- **A Cast-capable browser** (Chrome, or a Chromium-based browser with casting) on that computer, for finding the TV's serial number in step 3.

## 1. Create the developer account

1. Open the console: **https://cast.google.com/publish**
2. Sign in with the Google account you chose.
3. Follow its steps to create the developer account: accept the terms and pay the US$5 fee.

## 2. Add the Kyumus receiver

1. On the **Overview** or **Applications** page, click **Add New Application**.
2. Choose **Custom Receiver**. Not Styled Media Receiver: that one only restyles Google's player with CSS, and can't show lyrics or the spectrum.
3. Fill in:

   | Field | Value |
   |---|---|
   | Name | `Kyumus` |
   | URL | `https://kyumus.app/cast/` |
   | Supports relay casting | leave off |
   | Supports casting to audio-only devices | on (speakers then still get the music; the page just isn't seen) |

   The URL is where the receiver page will live. It doesn't have to exist yet, and it can be changed later in the console. It must be HTTPS once published; while testing, HTTP to a computer on the home network is allowed, but not `localhost`.
4. Click **Save**.
5. **Write down the application ID** it shows: 8 characters, letters and digits, like `A1B2C3D4`. This is what Kyumus needs.
6. Click **Done**.

Leave the app **unpublished**. Unpublished, only your registered devices (step 3) can load it, which is what we want while it's being built. The listing details (description, icon, sender details) are only needed for publishing, later.

## 3. Register the TV as a test device

A Google TV has several serial numbers. The console needs the **Cast software serial number**, not the hardware one on the sticker.

### Find the Cast serial number

Either way works:

- **Cast the console to the TV.** With **https://cast.google.com/publish** open in Chrome, click Chrome's menu → **Cast…**, and pick **Smart TV Pro**. The TV shows its serial number. Stop casting afterwards.
- **On the TV, in developer mode.**
  1. Settings → **System** → **About** → **Android TV OS build**: select it repeatedly, until the TV says you're now a developer.
  2. Then Settings → **Device Preferences** → **Google Cast** (on some models Settings → **System** → **Cast**). The Cast serial number is shown there.

### Add it

1. In the console, on the **Overview** or **Devices** page, click **Add New Device**.
2. **Serial number**: the Cast serial number you found.
3. **Description**: `TCL Smart TV Pro` (only a label for you).
4. Click **OK**.
5. **Wait about 15 minutes**, until the device's status reads **Ready for Testing**.
6. **Restart the TV**: unplug it from the mains, wait a few seconds, plug it back in. It only picks up the registration after a restart.

If the TV is ever factory reset, its Cast serial number changes: register the new one the same way.

## 4. Send back

- The **application ID** from step 2.
- That the TV shows **Ready for Testing** and has been restarted.

Then the receiver page gets built and hosted at the URL above, and Kyumus on the phone switches from Google's default receiver to this ID.

## Later: publishing

Publishing makes the receiver available on every Cast device, which the released app needs. Before that, the console's edit page wants the listing details:

- **Sender details**: Android package name `io.github.kyumus.Kyumus`.
- A title (50 characters at most), a description (80 at most), a category and a 512 × 512 icon.
- The URL must be HTTPS.

Then **Publish** on the Overview or Applications page, check the preview, and **Publish** again. Edits after that take effect only when republished. Google counts removed apps as strikes against the developer account, so publish once it's ready rather than to try things out.
