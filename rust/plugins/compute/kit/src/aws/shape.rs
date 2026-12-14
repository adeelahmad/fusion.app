//! What [`super::model`] is made of: services, operations and shapes, as gen.py writes them from AWS's
//! Smithy models (only what a call needs: names, where each member goes, and the kinds of values).

/// How a service is spoken to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    /// JSON with `x-amz-target` (`application/x-amz-json-1.0`).
    Json10,
    /// The same, 1.1.
    Json11,
    /// REST: the URI, query, headers and a JSON body.
    RestJson,
    /// REST with XML (S3).
    RestXml,
    /// A form in, XML out (STS, SNS, IAM).
    Query,
    /// EC2's own form of Query.
    Ec2Query,
}

/// One AWS service.
#[derive(Debug)]
pub struct Service {
    /// The model's file name in aws-sdk-rust (`sqs`, `cloudwatch-logs`).
    pub model: &'static str,
    /// The endpoint prefix (`sqs`, `api.sagemaker`, `events`).
    pub prefix: &'static str,
    /// The name it is signed with (`sqs`, `sagemaker`, `events`).
    pub signing: &'static str,
    pub protocol: Protocol,
    /// The API version (`Version=` in Query calls).
    pub version: &'static str,
    /// The service shape's name: the JSON protocol's target prefix (`AmazonSQS`).
    pub target: &'static str,
}

/// One operation.
#[derive(Debug)]
pub struct Op {
    /// Index into SERVICES.
    pub service: usize,
    pub name: &'static str,
    pub method: &'static str,
    /// The URI template (`/{Bucket}/{Key+}?x-id=GetObject`).
    pub uri: &'static str,
    /// The status it answers on success.
    pub code: u16,
    /// Indexes into SHAPES.
    pub input: usize,
    pub output: usize,
    /// The output's XML root name when it has its own (S3's `ListBucketResult`).
    pub out_xml: &'static str,
}

/// A kind of value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Struct,
    List,
    Map,
    Str,
    Int,
    Float,
    Bool,
    Time,
    Blob,
    Doc,
}

/// Where a member goes in a REST call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loc {
    Body,
    /// In the URI (`{Name}`, or `{Name+}` keeping `/`).
    Label,
    /// A query parameter named `http`.
    Query,
    /// Every key of a map as its own query parameter.
    QueryParams,
    /// A header named `http`.
    Header,
    /// Headers starting with `http` (S3's `x-amz-meta-`).
    Prefix,
    /// The whole body.
    Payload,
    /// The HTTP status (outputs).
    Status,
}

/// A member of a structure.
#[derive(Debug)]
pub struct Member {
    /// Its name as a node param (`queue_url`).
    pub snake: &'static str,
    /// Its name on the wire in a request, and in an answer.
    pub wire_in: &'static str,
    pub wire_out: &'static str,
    pub loc: Loc,
    /// The query parameter's or header's name.
    pub http: &'static str,
    /// A list or map written without a wrapper (XML, Query).
    pub flat: bool,
    /// An XML attribute, not an element.
    pub attr: bool,
    /// Index into SHAPES.
    pub shape: usize,
}

/// A shape: a structure's members, a list's item, a map's key and value.
#[derive(Debug)]
pub struct Shape {
    pub kind: Kind,
    pub members: &'static [Member],
    pub item: usize,
    pub key: usize,
    /// The XML name of a list's items (`member`, `item`), and of a map's key and value.
    pub item_name: &'static str,
    pub key_name: &'static str,
    pub value_name: &'static str,
}

impl Shape {
    /// The member a param names: its snake_case name or AWS's own, in any case (so a Step Functions
    /// definition's `Parameters` work as written: `Input` for Step Functions' `input`).
    pub fn member(&self, key: &str) -> Option<&'static Member> {
        self.members
            .iter()
            .find(|m| m.snake == key || m.wire_in == key || m.wire_out == key)
            .or_else(|| {
                self.members.iter().find(|m| {
                    m.wire_in.eq_ignore_ascii_case(key) || m.wire_out.eq_ignore_ascii_case(key)
                })
            })
    }

    /// The members' snake_case names, for a message.
    pub fn names(&self) -> String {
        self.members
            .iter()
            .filter(|m| m.loc != Loc::Status)
            .map(|m| m.snake)
            .collect::<Vec<_>>()
            .join(", ")
    }
}
