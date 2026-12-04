use std::{net::SocketAddr, time::Duration};

use async_snmp::{PduType, Value, message::CommunityMessage};
use tokio::{net::UdpSocket, time::timeout};
use tools_core::snmp::{RawSnmpSetItem, SnmpSetSpec, prepare_set};

#[tokio::test]
async fn prepared_set_discovers_scn_with_read_community_then_writes_with_write_community() {
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let spec = SnmpSetSpec::from_raw(
        "127.0.0.1".into(),
        peer.local_addr().unwrap().port(),
        Some("read".into()),
        "write".into(),
        Some("potok_ug405".into()),
        vec![RawSnmpSetItem {
            name: None,
            oid: "set_stage".into(),
            value: "3".into(),
            value_type: None,
        }],
    )
    .unwrap();

    timeout(Duration::from_secs(3), async {
        tokio::join!(
            async {
                let prepared = prepare_set(spec, Default::default()).await.unwrap();
                prepared.execute().await.unwrap();
            },
            async {
                let (message, source) = receive(&peer).await;
                let pdu = message.pdu.standard().unwrap();
                assert_eq!(message.community.as_ref(), b"read");
                assert_eq!(pdu.pdu_type, PduType::GetRequest);
                assert_eq!(pdu.varbinds[0].oid.to_string(), "1.3.6.1.4.1.13267.3.2.5.1.1.2.0");
                let mut response = pdu.to_response();
                response.varbinds[0].value = Value::OctetString(b"CO1".as_slice().into());
                let reply = CommunityMessage::new(message.version, message.community, response);
                peer.send_to(&reply.encode(), source).await.unwrap();

                let (message, source) = receive(&peer).await;
                let pdu = message.pdu.standard().unwrap();
                assert_eq!(message.community.as_ref(), b"write");
                assert_eq!(pdu.pdu_type, PduType::SetRequest);
                assert_eq!(
                    pdu.varbinds[0].oid.to_string(),
                    "1.3.6.1.4.1.13267.3.2.4.2.1.5.1.3.67.79.49"
                );
                assert_eq!(pdu.varbinds[0].value, Value::OctetString(vec![4].into()));
                let reply =
                    CommunityMessage::new(message.version, message.community, pdu.to_response());
                peer.send_to(&reply.encode(), source).await.unwrap();
            }
        );
    })
    .await
    .unwrap();
}

async fn receive(peer: &UdpSocket) -> (CommunityMessage, SocketAddr) {
    let mut buffer = [0; 2048];
    let (size, source) = peer.recv_from(&mut buffer).await.unwrap();
    let message = CommunityMessage::decode(buffer[..size].to_vec().into()).unwrap();
    (message, source)
}
