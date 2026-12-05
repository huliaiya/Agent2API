package com.agent2api.mobile;

import com.getcapacitor.JSObject;
import com.getcapacitor.Plugin;
import com.getcapacitor.PluginCall;
import com.getcapacitor.PluginMethod;
import com.getcapacitor.annotation.CapacitorPlugin;
import org.json.JSONObject;

/**
 * 界面侧的网关控制口。真正的启动/停止都在 {@link GatewayService} 里 ——
 * 插件不持有任何状态，避免「Activity 被回收但服务还在跑」时两边说法不一致。
 */
@CapacitorPlugin(name = "Gateway")
public class GatewayPlugin extends Plugin {

    @PluginMethod
    public void start(PluginCall call) {
        if (!GatewayBridge.ready()) {
            call.reject("原生网关库未加载：" + describe(GatewayBridge.loadError()));
            return;
        }
        Integer requested = call.getInt("port");
        int port = requested == null || requested < 1 || requested > 65535
                ? GatewayService.DEFAULT_PORT
                : requested;
        GatewayService.start(getContext(), port);
        call.resolve();
    }

    @PluginMethod
    public void stop(PluginCall call) {
        GatewayService.stop(getContext());
        call.resolve();
    }

    @PluginMethod
    public void status(PluginCall call) {
        JSObject result = new JSObject();
        result.put("available", GatewayBridge.ready());
        result.put("port", GatewayService.savedPort(getContext()));

        String address = GatewayService.lanAddress();
        result.put("lanAddress", address == null ? JSObject.NULL : address);

        if (!GatewayBridge.ready()) {
            result.put("running", false);
            result.put("error", describe(GatewayBridge.loadError()));
            call.resolve(result);
            return;
        }

        try {
            JSONObject state = new JSONObject(GatewayBridge.nativeStatus());
            result.put("running", state.optBoolean("running", false));
            if (state.has("port")) {
                result.put("port", state.optInt("port"));
            }
        } catch (Exception error) {
            result.put("running", false);
            result.put("error", describe(error.getMessage()));
        }
        call.resolve(result);
    }

    private static String describe(String reason) {
        return reason == null || reason.isEmpty() ? "未知原因" : reason;
    }
}
