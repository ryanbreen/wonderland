//! What the sender hears about a message, as RFC 3464 has it.
use crate::{relay::Reply, saved::Saved};
use std::io::{self, Write};

/// What became of a recipient.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Failed,
    Delivered,
    /// Handed to a relay that does not tell what becomes of it.
    Relayed,
}

pub struct Report<'a> {
    pub host: &'a [u8],
    pub sender: &'a [u8],
    /// The queue ID of the report itself.
    pub id: &'a str,
    /// The sender's own key for the message (-V).
    pub key: &'a [u8],
    pub fate: Fate,
    pub recipients: &'a [(Vec<u8>, Option<Reply>)],
    /// Whether the message follows the report, or only its header.
    pub whole: bool,
}

impl Report<'_> {
    pub fn write(&self, out: &mut dyn Write, message: &mut Saved) -> io::Result<()> {
        let mut line = |parts: &[&[u8]]| {
            out.write_all(&parts.concat())?;
            out.write_all(b"\n")
        };
        let boundary = [self.id.as_bytes(), b"/", self.host].concat();
        let failed = self.fate == Fate::Failed;
        line(&[b"Date: ", crate::now(crate::DATE)?.as_bytes()])?;
        line(&[
            b"From: Mail Delivery System <MAILER-DAEMON@",
            self.host,
            b">",
        ])?;
        line(&[b"To: ", self.sender])?;
        line(&[
            b"Subject: ",
            if failed {
                b"Undelivered mail returned to sender"
            } else {
                b"Your message was delivered"
            },
        ])?;
        line(&[b"Message-Id: <", self.id.as_bytes(), b"@", self.host, b">"])?;
        line(&[b"Auto-Submitted: auto-replied"])?;
        line(&[b"MIME-Version: 1.0"])?;
        line(&[b"Content-Type: multipart/report; report-type=delivery-status;"])?;
        line(&[b"\tboundary=\"", &boundary, b"\""])?;
        line(&[b"Content-Transfer-Encoding: 8bit"])?;
        line(&[])?;
        line(&[b"--", &boundary])?;
        line(&[])?;
        line(&[match self.fate {
            Fate::Failed => b"Your message was not delivered to these addresses:".as_slice(),
            Fate::Delivered => b"Your message was delivered to these addresses:",
            Fate::Relayed => {
                b"Your message went on to a mail server that tells no more for these addresses:"
            }
        }])?;
        for (address, reply) in self.recipients {
            line(&[])?;
            line(&[address])?;
            if let Some(reply) = reply {
                line(&[b"    ", reply.to_string().as_bytes()])?;
            }
        }
        line(&[])?;
        line(&[b"--", &boundary])?;
        line(&[b"Content-Type: message/delivery-status"])?;
        line(&[])?;
        if !self.key.is_empty() {
            line(&[b"Original-Envelope-Id: ", self.key])?;
        }
        line(&[b"Reporting-MTA: dns; ", self.host])?;
        for (address, reply) in self.recipients {
            line(&[])?;
            line(&[b"Final-Recipient: rfc822; ", address])?;
            line(&[
                b"Action: ",
                match self.fate {
                    Fate::Failed => b"failed".as_slice(),
                    Fate::Delivered => b"delivered",
                    Fate::Relayed => b"relayed",
                },
            ])?;
            let status = reply
                .as_ref()
                .map_or_else(|| "2.0.0".to_string(), Reply::status);
            line(&[b"Status: ", status.as_bytes()])?;
            if let Some(reply) = reply.as_ref().filter(|r| r.code != 0) {
                line(&[b"Diagnostic-Code: smtp; ", reply.to_string().as_bytes()])?;
            }
        }
        line(&[])?;
        line(&[b"--", &boundary])?;
        line(&[if self.whole {
            b"Content-Type: message/rfc822".as_slice()
        } else {
            b"Content-Type: text/rfc822-headers"
        }])?;
        line(&[b"Content-Transfer-Encoding: 8bit"])?;
        line(&[])?;
        message.copy(out, self.whole)?;
        out.write_all(&[b"\n--", &boundary[..], b"--\n"].concat())
    }
}
