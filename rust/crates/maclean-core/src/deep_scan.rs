use crate::date::Date;
use crate::document_versions::{self, DocumentVersionsReport};
use crate::mail_trash::{self, MailTrashReport};
use crate::permissions::{self, PermissionReport};
use crate::photos::{self, PhotosDuplicateReport};
use crate::protected_stores::{self, ProtectedStoreReport};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepReport {
    pub generated: Date,
    pub permissions: PermissionReport,
    pub photos: PhotosDuplicateReport,
    pub mail_trash: MailTrashReport,
    pub protected_stores: ProtectedStoreReport,
    pub document_versions: DocumentVersionsReport,
}

#[derive(Clone, Debug)]
pub struct DeepScanOptions {
    pub include_permissions: bool,
    pub include_photos: bool,
    pub include_mail_trash: bool,
    pub include_protected_stores: bool,
    pub include_document_versions: bool,
    pub include_similar_photos: bool,
}

impl Default for DeepScanOptions {
    fn default() -> DeepScanOptions {
        DeepScanOptions {
            include_permissions: true,
            include_photos: true,
            include_mail_trash: true,
            include_protected_stores: true,
            include_document_versions: true,
            include_similar_photos: false,
        }
    }
}

pub fn scan(home: &Path, options: &DeepScanOptions) -> DeepReport {
    DeepReport {
        generated: Date::now(),
        permissions: if options.include_permissions {
            permissions::scan(home, None)
        } else {
            PermissionReport::empty()
        },
        photos: if options.include_photos {
            photos::scan(home, None, options.include_similar_photos, 10)
        } else {
            PhotosDuplicateReport::empty()
        },
        mail_trash: if options.include_mail_trash {
            mail_trash::scan(home, false)
        } else {
            MailTrashReport::empty()
        },
        protected_stores: if options.include_protected_stores {
            protected_stores::scan(&protected_stores::ProtectedStoreScanOptions {
                home: home.to_path_buf(),
                ..protected_stores::ProtectedStoreScanOptions::default()
            })
        } else {
            ProtectedStoreReport::empty()
        },
        document_versions: if options.include_document_versions {
            document_versions::scan(home, None, 14_400.0, 8_000)
        } else {
            DocumentVersionsReport::empty()
        },
    }
}
