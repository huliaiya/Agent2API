package com.agent2api.mobile;

/**
 * 网关原生库的 JNI 入口。
 *
 * <p>库加载失败不往调用方抛 —— 静态块里抛出的 {@link UnsatisfiedLinkError} 会被包成
 * {@link ExceptionInInitializerError}，第一次触碰这个类的地方会莫名其妙崩掉。这里把它
 * 记下来，由 {@link GatewayPlugin#status} 原样报给界面，用户至少知道是「这台设备的
 * ABI 没打进包」还是「so 缺符号」。
 */
final class GatewayBridge {
    private static volatile String loadError;

    static {
        try {
            System.loadLibrary("agent2api_gateway");
        } catch (UnsatisfiedLinkError error) {
            loadError = error.getMessage();
        }
    }

    private GatewayBridge() {}

    static boolean ready() {
        return loadError == null;
    }

    static String loadError() {
        return loadError;
    }

    /** 返回 {"ok":true,"port":N} 或 {"ok":false,"error":"…"}。幂等。 */
    static native String nativeStart(String homeDir, int port, String host);

    /** 返回 {"ok":true} 或 {"ok":false,"error":"…"}。没在跑也算成功。 */
    static native String nativeStop();

    /** 返回 {"ok":true,"running":bool,"port":N}。 */
    static native String nativeStatus();
}
