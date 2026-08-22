export const config = {
  port: parseInt(process.env.PORT || '3000', 10),
  jwtSecret: process.env.JWT_SECRET || 'jwt-secret-change-me',
  announcedIp: process.env.ANNOUNCED_IP || '127.0.0.1',
  maxWorkers: parseInt(process.env.MAX_WORKERS || '4', 10),

  mediasoup: {
    worker: {
      rtcMinPort: parseInt(process.env.RTC_MIN_PORT || '40000', 10),
      rtcMaxPort: parseInt(process.env.RTC_MAX_PORT || '49999', 10),
      logLevel: 'warn',
    },
    router: {
      mediaCodecs: [
        {
          kind: 'audio',
          mimeType: 'audio/opus',
          clockRate: 48000,
          channels: 2,
          parameters: {
            'useinbandfec': 1,
            'usedtx': 0,
            'minptime': 10,
            'maxaveragebitrate': 32000,
          },
        },
      ],
    },
    webRtcTransport: {
      listenIps: [{ ip: '0.0.0.0', announcedIp: process.env.ANNOUNCED_IP || '127.0.0.1' }],
      enableUdp: true,
      enableTcp: true,
      preferUdp: true,
      initialAvailableOutgoingBitrate: 100000,
      minimumAvailableOutgoingBitrate: 50000,
      enableSctp: false,
    },
  },
};
