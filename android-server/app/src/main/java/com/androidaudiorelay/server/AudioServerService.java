package com.androidaudiorelay.server;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.media.AudioTrack;
import android.media.MediaRecorder;
import android.os.Build;
import android.os.IBinder;
import android.os.PowerManager;
import android.util.Log;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.net.StandardSocketOptions;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.channels.DatagramChannel;

public class AudioServerService extends Service {
    private static final String TAG = "AudioRelayServer";

    // ---- Protocol constants (must match PROTOCOL.md) ----
    private static final int MAGIC = 0x41554452; // "AUDR"
    private static final int VERSION = 1;
    private static final int CONTROL_PORT = 47111;
    private static final int DOWNLINK_PORT = 47112; // Mac -> Android: play on speaker
    private static final int UPLINK_PORT = 47113;   // Android -> Mac: capture from mic
    private static final int SAMPLE_RATE = 48000;
    private static final int CHANNELS = 1; // mono
    private static final int FRAME_SAMPLES = 480; // 10 ms at 48 kHz mono
    private static final int FRAME_BYTES = FRAME_SAMPLES * 2; // S16LE = 2 bytes/sample

    // ---- Audio ----
    private AudioRecord audioRecord;
    private AudioTrack audioTrack;
    private PowerManager.WakeLock wakeLock;
    private AudioManager audioManager;

    // ---- Networking ----
    private volatile boolean running = false;
    private Socket controlSocket;
    private DatagramSocket downlinkSocket;
    private DatagramSocket uplinkSocket;
    private InetAddress macAddress; // learned from first downlink packet

    @Override
    public void onCreate() {
        super.onCreate();
        Log.i(TAG, "onCreate");

        PowerManager pm = (PowerManager) getSystemService(POWER_SERVICE);
        wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "AudioRelay:WakeLock");
        wakeLock.acquire();

        audioManager = (AudioManager) getSystemService(Context.AUDIO_SERVICE);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        Log.i(TAG, "onStartCommand");
        startForeground(1, buildNotification());
        running = true;
        new Thread(this::runServer, "audio-server").start();
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        Log.i(TAG, "onDestroy");
        running = false;
        try { if (controlSocket != null) controlSocket.close(); } catch (Exception ignored) {}
        try { if (downlinkSocket != null) downlinkSocket.close(); } catch (Exception ignored) {}
        try { if (uplinkSocket != null) uplinkSocket.close(); } catch (Exception ignored) {}
        stopAudio();
        if (wakeLock != null && wakeLock.isHeld()) wakeLock.release();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    // ========================================================================
    // Server loop
    // ========================================================================
    private void runServer() {
        try {
            // Start audio capture + playback first
            startAudio();

            // UDP sockets with SO_REUSEADDR so we can rebind quickly after restart
            DatagramChannel downlinkChannel = DatagramChannel.open();
            downlinkChannel.setOption(StandardSocketOptions.SO_REUSEADDR, true);
            downlinkChannel.bind(new InetSocketAddress(DOWNLINK_PORT));
            downlinkSocket = downlinkChannel.socket();
            downlinkSocket.setSoTimeout(100);

            DatagramChannel uplinkChannel = DatagramChannel.open();
            uplinkChannel.setOption(StandardSocketOptions.SO_REUSEADDR, true);
            uplinkChannel.bind(new InetSocketAddress(UPLINK_PORT));
            uplinkSocket = uplinkChannel.socket();
            uplinkSocket.setSoTimeout(100);

            // TCP control socket
            ServerSocket serverSocket = new ServerSocket();
            serverSocket.setReuseAddress(true);
            serverSocket.bind(new InetSocketAddress(CONTROL_PORT));
            serverSocket.setSoTimeout(100);

            Log.i(TAG, "Server listening on control port " + CONTROL_PORT);

            while (running) {
                // Accept control connection (non-blocking poll)
                try {
                    Socket client = serverSocket.accept();
                    if (controlSocket != null) {
                        try { controlSocket.close(); } catch (Exception ignored) {}
                    }
                    controlSocket = client;
                    new Thread(() -> handleControl(controlSocket), "control-handler").start();
                } catch (java.net.SocketTimeoutException e) {
                    // No connection yet — continue polling
                }

                // Downlink: Mac -> Android audio (play on speaker)
                try {
                    byte[] buf = new byte[2048];
                    DatagramPacket packet = new DatagramPacket(buf, buf.length);
                    downlinkSocket.receive(packet);
                    macAddress = packet.getAddress();
                    handleDownlink(packet.getData(), packet.getLength());
                } catch (java.net.SocketTimeoutException e) {
                    // No audio packet — continue
                } catch (IOException e) {
                    if (running) Log.e(TAG, "downlink error", e);
                }

                // Uplink: Android -> Mac audio (capture from mic, send over UDP)
                try {
                    byte[] pcm = new byte[FRAME_BYTES];
                    int read = audioRecord.read(pcm, 0, pcm.length);
                    if (read > 0 && macAddress != null && uplinkSocket != null) {
                        byte[] frame = buildAudioFrame(pcm, read);
                        DatagramPacket out = new DatagramPacket(frame, frame.length, macAddress, UPLINK_PORT);
                        uplinkSocket.send(out);
                    }
                } catch (IOException e) {
                    if (running) Log.e(TAG, "uplink send error", e);
                }
            }

            serverSocket.close();
        } catch (Exception e) {
            Log.e(TAG, "server loop fatal", e);
        }
    }

    // ========================================================================
    // Control channel (TCP) — HELLO / HELLO_ACK / HEARTBEAT / DISCONNECT
    // ========================================================================
    private void handleControl(Socket sock) {
        try (InputStream in = sock.getInputStream(); OutputStream out = sock.getOutputStream()) {
            byte[] headerAndCrc = new byte[32]; // 28 header + 4 CRC
            while (running && !sock.isClosed()) {
                int got = readFully(in, headerAndCrc);
                if (got != 32) break;

                // Verify CRC over header (first 28 bytes)
                int expectedCrc = ByteBuffer.wrap(headerAndCrc, 28, 4).order(ByteOrder.LITTLE_ENDIAN).getInt();
                int actualCrc = crc32(headerAndCrc, 0, 28);
                if (expectedCrc != actualCrc) {
                    Log.w(TAG, "control channel CRC mismatch");
                    break;
                }

                byte[] header = new byte[28];
                System.arraycopy(headerAndCrc, 0, header, 0, 28);
                if (!checkMagic(header)) break;

                int version = ByteBuffer.wrap(header, 4, 2).order(ByteOrder.LITTLE_ENDIAN).getShort() & 0xFFFF;
                int msgType = header[6] & 0xFF;
                int seqNum = ByteBuffer.wrap(header, 8, 4).order(ByteOrder.LITTLE_ENDIAN).getInt();
                int payloadLen = ByteBuffer.wrap(header, 24, 4).order(ByteOrder.LITTLE_ENDIAN).getInt();

                if (msgType == 0x00) { // HELLO
                    Log.i(TAG, "HELLO received, v=" + version + " seq=" + seqNum);
                    // Learn Mac's IP from TCP control channel so we can send
                    // audio back even before receiving any downlink UDP packet.
                    macAddress = sock.getInetAddress();
                    Log.i(TAG, "Learned Mac address: " + macAddress.getHostAddress());
                    sendHelloAck(out, seqNum);
                } else if (msgType == 0x04) { // DISCONNECT
                    Log.i(TAG, "DISCONNECT received");
                    break;
                } else if (msgType == 0x03) { // HEARTBEAT
                    // No reply needed — client tracks missed heartbeats
                }
            }
        } catch (IOException e) {
            if (running) Log.e(TAG, "control channel error", e);
        } finally {
            try { sock.close(); } catch (Exception ignored) {}
            controlSocket = null;
        }
    }

    private void sendHelloAck(OutputStream out, int clientSeq) throws IOException {
        ByteBuffer hb = ByteBuffer.allocate(28).order(ByteOrder.LITTLE_ENDIAN);
        hb.putInt(MAGIC);
        hb.putShort((short) VERSION);
        hb.put((byte) 0x01); // HELLO_ACK
        hb.put((byte) 0);    // flags
        hb.putInt(clientSeq);
        hb.putLong(0); // timestamp_ns (not used in ack)
        hb.putShort((short) SAMPLE_RATE);
        hb.put((byte) CHANNELS);
        hb.put((byte) 0x00); // S16LE
        hb.putInt(0); // payload_len
        byte[] header = hb.array();

        // CRC32 over header
        int crc = crc32(header);
        byte[] crcBytes = ByteBuffer.allocate(4).order(ByteOrder.LITTLE_ENDIAN).putInt(crc).array();

        out.write(header);
        out.write(crcBytes);
        out.flush();
        Log.i(TAG, "HELLO_ACK sent (rate=" + SAMPLE_RATE + ", ch=" + CHANNELS + ")");
    }

    // ========================================================================
    // Downlink audio (Mac -> Android)
    // ========================================================================
    private void handleDownlink(byte[] data, int len) {
        if (len < 32) return; // header + crc minimum
        if (!checkMagic(data)) return;

        int payloadLen = ByteBuffer.wrap(data, 24, 4).order(ByteOrder.LITTLE_ENDIAN).getInt();
        if (payloadLen > len - 32) return;

        // Verify CRC
        int expectedCrc = ByteBuffer.wrap(data, 28 + payloadLen, 4).order(ByteOrder.LITTLE_ENDIAN).getInt();
        int actualCrc = crc32(data, 0, 28 + payloadLen);
        if (expectedCrc != actualCrc) {
            Log.w(TAG, "downlink CRC mismatch");
            return;
        }

        byte[] payload = new byte[payloadLen];
        System.arraycopy(data, 28, payload, 0, payloadLen);

        // Decode PCM16 -> play
        short[] samples = new short[payloadLen / 2];
        ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer().get(samples);
        if (audioTrack != null) {
            audioTrack.write(samples, 0, samples.length);
        }
    }

    // ========================================================================
    // Audio
    // ========================================================================
    private void startAudio() {
        int recordBufSize = AudioRecord.getMinBufferSize(SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
        audioRecord = new AudioRecord(
                MediaRecorder.AudioSource.MIC,
                SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                Math.max(recordBufSize, FRAME_BYTES * 4)
        );
        audioRecord.startRecording();

        int trackBufSize = AudioTrack.getMinBufferSize(SAMPLE_RATE,
                AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT);
        audioTrack = new AudioTrack(
                AudioManager.STREAM_MUSIC,
                SAMPLE_RATE,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                Math.max(trackBufSize, FRAME_BYTES * 4),
                AudioTrack.MODE_STREAM
        );
        audioTrack.play();

        Log.i(TAG, "Audio started: recordBuf=" + recordBufSize + " trackBuf=" + trackBufSize);
    }

    private void stopAudio() {
        if (audioRecord != null) {
            audioRecord.stop();
            audioRecord.release();
            audioRecord = null;
        }
        if (audioTrack != null) {
            audioTrack.stop();
            audioTrack.release();
            audioTrack = null;
        }
    }

    // ========================================================================
    // Protocol helpers
    // ========================================================================
    private boolean checkMagic(byte[] data) {
        int m = ByteBuffer.wrap(data, 0, 4).order(ByteOrder.LITTLE_ENDIAN).getInt();
        return m == MAGIC;
    }

    private byte[] buildAudioFrame(byte[] pcm, int pcmLen) {
        ByteBuffer hb = ByteBuffer.allocate(28).order(ByteOrder.LITTLE_ENDIAN);
        hb.putInt(MAGIC);
        hb.putShort((short) VERSION);
        hb.put((byte) 0x02); // AUDIO_FRAME
        hb.put((byte) 0);    // flags
        hb.putInt(0); // seq_num (simple: not tracked per direction in v1)
        hb.putLong(0); // timestamp_ns
        hb.putShort((short) SAMPLE_RATE);
        hb.put((byte) CHANNELS);
        hb.put((byte) 0x00); // S16Le
        hb.putInt(pcmLen);
        byte[] header = hb.array();

        // Compute CRC over header + payload in one pass (matches Rust implementation)
        byte[] combined = new byte[28 + pcmLen];
        System.arraycopy(header, 0, combined, 0, 28);
        System.arraycopy(pcm, 0, combined, 28, pcmLen);
        int crc = crc32(combined);

        ByteBuffer out = ByteBuffer.allocate(28 + pcmLen + 4).order(ByteOrder.LITTLE_ENDIAN);
        out.put(header);
        out.put(pcm, 0, pcmLen);
        out.putInt(crc);
        return out.array();
    }

    // CRC32 (ISO-HDLC reflected, polynomial 0xEDB88320) — matches Rust impl
    private static int crc32(byte[] data) {
        return crc32(data, 0, data.length);
    }

    private static int crc32(byte[] data, int off, int len) {
        int crc = 0xFFFFFFFF;
        for (int i = off; i < off + len; i++) {
            crc ^= (data[i] & 0xFF);
            for (int j = 0; j < 8; j++) {
                if ((crc & 1) == 1) {
                    crc = (crc >>> 1) ^ 0xEDB88320;
                } else {
                    crc >>>= 1;
                }
            }
        }
        return ~crc;
    }

    private static int crc32WithSeed(int seed, byte[] data, int len) {
        int crc = seed;
        for (int i = 0; i < len; i++) {
            crc ^= (data[i] & 0xFF);
            for (int j = 0; j < 8; j++) {
                if ((crc & 1) == 1) {
                    crc = (crc >>> 1) ^ 0xEDB88320;
                } else {
                    crc >>>= 1;
                }
            }
        }
        return ~crc;
    }

    private static int readFully(InputStream in, byte[] buf) throws IOException {
        int total = 0;
        while (total < buf.length) {
            int r = in.read(buf, total, buf.length - total);
            if (r < 0) return total;
            total += r;
        }
        return total;
    }

    private Notification buildNotification() {
        String channelId = "audio_relay_channel";
        NotificationManager nm = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationChannel channel = new NotificationChannel(channelId,
                    "Audio Relay Server", NotificationManager.IMPORTANCE_LOW);
            nm.createNotificationChannel(channel);
        }
        Intent intent = new Intent(this, MainActivity.class);
        intent.setFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK);
        PendingIntent pendingIntent = PendingIntent.getActivity(this, 0, intent,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        return new Notification.Builder(this, channelId)
                .setContentTitle("Audio Relay Server")
                .setContentText("Routing audio over WiFi/USB to Mac")
                .setSmallIcon(android.R.drawable.ic_dialog_info)
                .setContentIntent(pendingIntent)
                .build();
    }
}
