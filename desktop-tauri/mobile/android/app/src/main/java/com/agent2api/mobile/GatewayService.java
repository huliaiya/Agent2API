package com.agent2api.mobile;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.IBinder;
import androidx.core.app.NotificationCompat;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.NetworkInterface;
import java.util.Collections;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * 承载网关的前台服务。
 *
 * <p>为什么非得是前台服务：网关是一个要长期活着的 TCP 监听。放在 Activity 里，
 * 用户一退到后台系统就会在几十秒内冻结进程，监听跟着断；只有前台服务能拿到
 * 持续的调度配额。
 *
 * <p>为什么用 {@code specialUse} 而不是 {@code dataSync}：Android 15 起
 * {@code dataSync} 有 6 小时/24 小时的硬性配额，超时由系统直接停掉服务。
 * 一个「让局域网设备随时能调用的网关」不能有这种上限。{@code specialUse} 是
 * 官方给「不属于其他类别、需要长期运行」的场景留的出口，代价是上架 Play 时
 * 要单独说明 —— 这个包自用分发，不走商店。
 *
 * <p>原生侧初始化（建库、跑迁移）可能耗时几秒，所以放到单线程队列里，
 * {@code startForeground} 先调用 —— 它有 5 秒硬超时，超了进程会被杀。
 */
public class GatewayService extends Service {
    static final String EXTRA_PORT = "port";
    static final int DEFAULT_PORT = 3065;

    private static final String CHANNEL_ID = "gateway";
    private static final int NOTIFICATION_ID = 0x2A31;
    private static final String PREFS = "gateway";
    private static final String KEY_PORT = "port";

    private static final ExecutorService WORKER = Executors.newSingleThreadExecutor();

    static void start(Context context, int port) {
        Intent intent = new Intent(context, GatewayService.class).putExtra(EXTRA_PORT, port);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            context.startForegroundService(intent);
        } else {
            context.startService(intent);
        }
    }

    static void stop(Context context) {
        context.stopService(new Intent(context, GatewayService.class));
    }

    static int savedPort(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .getInt(KEY_PORT, DEFAULT_PORT);
    }

    /**
     * 当前局域网 IPv4。优先 Wi-Fi 网卡 —— 手机同时开着移动数据时，
     * 蜂窝地址对同网段设备毫无意义。
     */
    static String lanAddress() {
        String fallback = null;
        try {
            for (NetworkInterface nic : Collections.list(NetworkInterface.getNetworkInterfaces())) {
                if (!nic.isUp() || nic.isLoopback()) {
                    continue;
                }
                String name = nic.getName() == null ? "" : nic.getName();
                for (InetAddress address : Collections.list(nic.getInetAddresses())) {
                    if (!(address instanceof Inet4Address) || address.isLoopbackAddress()
                            || address.isLinkLocalAddress()) {
                        continue;
                    }
                    String host = address.getHostAddress();
                    if (name.startsWith("wlan") || name.startsWith("ap")) {
                        return host;
                    }
                    if (fallback == null) {
                        fallback = host;
                    }
                }
            }
        } catch (Exception ignored) {
            // 网卡枚举在某些 ROM 上会抛，拿不到就返回 null，界面自行降级
        }
        return fallback;
    }

    /** 有 Wi-Fi 锁时地址才稳定；拿不到锁也不影响网关本身。 */
    @SuppressWarnings("deprecation")
    private static void holdWifi(Context context) {
        try {
            WifiManager wifi = (WifiManager) context.getApplicationContext()
                    .getSystemService(Context.WIFI_SERVICE);
            if (wifi != null) {
                wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "agent2api:gateway").acquire();
            }
        } catch (Exception ignored) {
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public void onCreate() {
        super.onCreate();
        createChannel();
        holdWifi(this);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        // START_STICKY 重启时 intent 为 null，端口从偏好里取上次的值。
        int port = intent != null && intent.hasExtra(EXTRA_PORT)
                ? intent.getIntExtra(EXTRA_PORT, DEFAULT_PORT)
                : savedPort(this);
        getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putInt(KEY_PORT, port).apply();

        Notification notification = buildNotification("正在启动…");
        // SPECIAL_USE 是 API 34 才有的类型常量；29–33 上传未知类型会被
        // startForeground 直接抛 IllegalArgumentException，所以只在 34+ 传。
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            startForeground(NOTIFICATION_ID, notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE);
        } else {
            startForeground(NOTIFICATION_ID, notification);
        }

        WORKER.execute(() -> {
            String reply;
            if (GatewayBridge.ready()) {
                reply = GatewayBridge.nativeStart(getFilesDir().getAbsolutePath(), port, "0.0.0.0");
            } else {
                reply = "{\"ok\":false,\"error\":\"原生库未加载\"}";
            }
            notifyState(reply);
        });

        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        // 原生停止要等连接排空（最多 8 秒），不能在主线程等；
        // 库没加载成功时调 native 方法会抛 UnsatisfiedLinkError。
        WORKER.execute(() -> {
            if (GatewayBridge.ready()) GatewayBridge.nativeStop();
        });
        super.onDestroy();
    }

    private void notifyState(String reply) {
        boolean ok = reply != null && reply.contains("\"ok\":true");
        String address = lanAddress();
        String text;
        if (!ok) {
            text = "启动失败，打开 App 查看原因";
        } else if (address == null) {
            text = "未连接局域网，接上 Wi-Fi 后其他设备才能访问";
        } else {
            text = "http://" + address + ":" + savedPort(this);
        }
        NotificationManager manager = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (manager != null) {
            manager.notify(NOTIFICATION_ID, buildNotification(text));
        }
    }

    private Notification buildNotification(String text) {
        PendingIntent launch = PendingIntent.getActivity(
                this,
                0,
                new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);

        return new NotificationCompat.Builder(this, CHANNEL_ID)
                .setContentTitle("Agent2API 网关")
                .setContentText(text)
                .setSmallIcon(R.mipmap.ic_launcher)
                .setContentIntent(launch)
                .setOngoing(true)
                .setSilent(true)
                .setPriority(NotificationCompat.PRIORITY_LOW)
                .build();
    }

    private void createChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        NotificationManager manager = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (manager == null || manager.getNotificationChannel(CHANNEL_ID) != null) {
            return;
        }
        NotificationChannel channel = new NotificationChannel(
                CHANNEL_ID, "网关运行状态", NotificationManager.IMPORTANCE_LOW);
        channel.setDescription("显示本机网关的监听地址");
        channel.setShowBadge(false);
        manager.createNotificationChannel(channel);
    }
}
