package com.androidaudiorelay.server;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.widget.Toast;

public class MainActivity extends Activity {

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        // Start the headless audio server service and finish immediately.
        // The service runs in the foreground with a persistent notification.
        Intent serviceIntent = new Intent(this, AudioServerService.class);
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.O) {
            startForegroundService(serviceIntent);
        } else {
            startService(serviceIntent);
        }
        Toast.makeText(this, "Audio Relay Server running", Toast.LENGTH_SHORT).show();
        finish();
    }
}
